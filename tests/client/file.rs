// This file is part of the rusftp project
//
// Copyright (C) ANEO, 2024-2024. All rights reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License")
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::future::Future;
use std::io::SeekFrom;
use std::pin::pin;

use bytes::Bytes;
use futures::FutureExt;
use rusftp::client::File;
use rusftp::message::{Data, Handle, Message, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, DuplexStream};

use crate::server::Server;

const HANDLE: Handle = Handle(Bytes::from_static(b"handle"));

/// Server of a single file, whose operations can be cancelled
async fn open(content: &[u8]) -> (File, FileServer) {
    let (client, server) = Server::connect().await;
    let content = content.to_vec();
    (File::new(client, HANDLE), FileServer { server, content })
}

struct FileServer {
    server: Server<DuplexStream>,
    content: Vec<u8>,
}

impl FileServer {
    async fn serve_one(&mut self) {
        let (id, message) = self.server.recv().await;
        match message {
            Message::Read(read) => {
                let start = self.content.len().min(read.offset as usize);
                let end = self.content.len().min(start + read.length as usize);
                match &self.content[start..end] {
                    [] => self.server.reply(id, StatusCode::Eof.to_status("")).await,
                    data => self.server.reply(id, Data::from(data)).await,
                }
            }
            Message::Write(write) => {
                let start = write.offset as usize;
                let end = start + write.data.len();
                self.content.resize(self.content.len().max(end), 0);
                self.content[start..end].copy_from_slice(&write.data);
                self.server.reply_ok(id).await;
            }
            message => panic!("{message:?}"),
        }
    }

    /// Serve the file until the operation completes
    async fn during<T>(&mut self, operation: impl Future<Output = T>) -> T {
        let mut operation = pin!(operation);
        loop {
            tokio::select! {
                biased;
                result = &mut operation => return result,
                () = self.serve_one() => (),
            }
        }
    }
}

/// Start an operation, and drop it before its reply
fn cancel(operation: impl Future) {
    assert!(pin!(operation).now_or_never().is_none());
}

#[tokio::test]
async fn write_after_cancelled_write() {
    // Longer, shorter, empty, and prefix of the cancelled data
    for next in ["SECOND-MESSAGE", "2nd", "", "fir"] {
        let (mut file, mut server) = open(b"").await;

        cancel(AsyncWriteExt::write(&mut file, b"first"));
        server
            .during(file.write_all(next.as_bytes()))
            .await
            .unwrap();
        server.during(file.flush()).await.unwrap();

        assert_eq!(server.content, format!("first{next}").as_bytes());
    }
}

#[tokio::test]
async fn retried_write_is_written_once() {
    let (mut file, mut server) = open(b"").await;

    cancel(AsyncWriteExt::write(&mut file, b"first"));
    server
        .during(file.write_all(b"first, second"))
        .await
        .unwrap();

    assert_eq!(server.content, b"first, second");
}

#[tokio::test]
async fn read_after_cancelled_operation() {
    let (mut file, mut server) = open(b"0123456789").await;
    let mut buffer = [0; 4];

    // The cancelled read has a larger buffer
    cancel(AsyncReadExt::read(&mut file, &mut [0; 4096]));
    server.during(file.read_exact(&mut buffer)).await.unwrap();
    assert_eq!(&buffer, b"0123");

    cancel(AsyncWriteExt::write(&mut file, b"ab"));
    server.during(file.read_exact(&mut buffer)).await.unwrap();
    assert_eq!(&buffer, b"6789");
    assert_eq!(
        server
            .during(AsyncReadExt::read(&mut file, &mut buffer))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn error_of_cancelled_write_is_reported() {
    let (mut file, server) = open(b"").await;
    let mut server = server.server;

    cancel(AsyncWriteExt::write(&mut file, b"first"));
    let (id, _) = server.recv().await;
    let failure = StatusCode::Failure.to_status("no space left");
    server.reply(id, failure).await;

    file.seek(SeekFrom::Start(0)).await.unwrap_err();
    file.seek(SeekFrom::Start(0)).await.unwrap();
}

#[tokio::test]
async fn use_after_connection_lost() {
    let (mut file, server) = open(b"").await;
    drop(server);

    // The first operation can be sent before the client notices
    for _ in 0..3 {
        file.write_all(b"data").await.unwrap_err();
        AsyncReadExt::read(&mut file, &mut [0; 4])
            .await
            .unwrap_err();
    }
    file.shutdown().await.unwrap_err();
    file.shutdown().await.unwrap();
}
