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
use std::pin::pin;

use bytes::Bytes;
use futures::{FutureExt, StreamExt};
use rusftp::client::{Dir, Error, File, SftpClient};
use rusftp::message::{Attrs, Handle, Message, Name, NameEntry, StatusCode};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::server::Server;

const HANDLE: Handle = Handle(Bytes::from_static(b"handle"));

fn names<const N: usize>(names: [&str; N]) -> Name {
    let entry = |name: &str| NameEntry {
        filename: name.into(),
        long_name: Bytes::new(),
        attrs: Attrs::new(),
    };
    Name(names.map(entry).into())
}

/// The server can give the handle to another file once closed: it must be closed only once
#[tokio::test]
async fn shutdown_closes_once() {
    let (client, mut server) = Server::connect().await;
    let mut file = File::new(client, HANDLE);
    let mut clone = file.clone();

    // Not the last reference
    clone.shutdown().await.unwrap();
    assert!(!file.is_closed());

    // Cancelled, then resumed
    assert!(pin!(file.shutdown()).now_or_never().is_none());
    assert!(file.is_closed());
    let id = server.recv_close(HANDLE).await;
    server.reply_ok(id).await;
    file.shutdown().await.unwrap();

    drop((file, clone));
    server.finish().await;
}

#[tokio::test]
async fn cancelled_close_is_resumed() {
    let (client, mut server) = Server::connect().await;
    let mut file = File::new(client.clone(), HANDLE);
    let mut dir = Dir::new(client, HANDLE);

    assert!(pin!(file.close()).now_or_never().is_none());
    assert!(pin!(dir.close()).now_or_never().is_none());
    for _ in 0..2 {
        let id = server.recv_close(HANDLE).await;
        let failure = StatusCode::Failure.to_status("close failed");
        server.reply(id, failure).await;
    }
    assert!(matches!(file.close().await, Err(Error::Sftp(_))));
    assert!(matches!(dir.close().await, Err(Error::Sftp(_))));

    drop((file, dir));
    server.finish().await;
}

/// The handle is closed whether the future is dropped before or after the reply is received
#[tokio::test]
async fn dropped_open_closes_the_handle() {
    async fn check<F: Future>(server: &mut Server<DuplexStream>, open: F) {
        let (id, _) = server.recv().await;
        drop(open);
        server.reply(id, HANDLE).await;
        let id = server.recv_close(HANDLE).await;
        server.reply_ok(id).await;
    }

    let (client, mut server) = Server::connect().await;
    check(&mut server, client.open("file")).await;
    check(&mut server, client.opendir("dir")).await;
    check(&mut server, client.readdir("dir")).await;

    let open = client.open("file");
    let (id, _) = server.recv().await;
    server.reply(id, HANDLE).await;
    // Once `stat` is answered, the previous reply has been received
    let stat = client.stat("file");
    let (id, _) = server.recv().await;
    server.reply(id, Attrs::new()).await;
    stat.await.unwrap();
    drop(open);
    let id = server.recv_close(HANDLE).await;
    server.reply_ok(id).await;

    drop(client);
    server.finish().await;
}

/// Answer the requests of a `readdir`: `Eof` after the last batch
async fn serve_dir<const N: usize>(server: &mut Server<DuplexStream>, batches: [Name; N]) {
    let (id, message) = server.recv().await;
    assert!(matches!(message, Message::OpenDir(_)), "{message:?}");
    server.reply(id, HANDLE).await;

    let batches = batches.map(Message::from).into_iter();
    let eof = Message::from(StatusCode::Eof.to_status(""));
    for batch in batches.chain([eof]) {
        match server.recv().await {
            (id, Message::ReadDir(_)) => server.reply(id, batch).await,
            // The client can stop before the end
            (id, message) => {
                assert!(matches!(message, Message::Close(_)), "{message:?}");
                return server.reply_ok(id).await;
            }
        }
    }
    let id = server.recv_close(HANDLE).await;
    server.reply_ok(id).await;
}

#[tokio::test]
async fn readdir_with_empty_batch() {
    // The future does not borrow the client
    fn list(client: SftpClient) -> impl Future<Output = Result<Name, Error>> {
        client.readdir("dir")
    }

    let (client, mut server) = Server::connect().await;
    let batches = [names(["a", "b"]), names([]), names(["c"])];
    let (entries, ()) = tokio::join!(list(client), serve_dir(&mut server, batches));
    assert_eq!(entries.unwrap(), names(["a", "b", "c"]));
    server.finish().await;
}

#[tokio::test]
async fn readdir_refuses_paths() {
    let (client, mut server) = Server::connect().await;
    let batches = || [names(["a", "../../b"])];

    let (entries, ()) = tokio::join!(client.readdir("dir"), serve_dir(&mut server, batches()));
    assert!(matches!(entries, Err(Error::Sftp(_))), "{entries:?}");

    let list = async {
        let mut dir = client.opendir("dir").await.unwrap();
        assert_eq!(dir.next().await.unwrap().unwrap(), names(["a"])[0]);
        assert!(dir.next().await.unwrap().is_err());
    };
    tokio::join!(list, serve_dir(&mut server, batches()));

    drop(client);
    server.finish().await;
}
