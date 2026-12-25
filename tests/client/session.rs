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

use std::time::Duration;

use bytes::Bytes;
use rusftp::client::{Error, SftpClient};
use rusftp::message::{Attrs, Data, Handle, Message, StatusCode};
use tokio::io::{AsyncWriteExt, BufStream, duplex};
use tokio::time::timeout;

use crate::server::Server;

const HANDLE: Handle = Handle(Bytes::from_static(b"handle"));
const CHUNK: usize = 32 * 1024;

fn is_connection_lost<T>(result: Result<T, Error>) -> bool {
    matches!(result, Err(Error::Sftp(status)) if status.code == StatusCode::ConnectionLost)
}

/// Both directions exceed the capacity of the stream
#[tokio::test]
async fn sends_while_receiving() {
    let (client, mut server) = Server::connect().await;

    let requests = (0..100).map(|_| {
        let read = client.read(HANDLE, 0, CHUNK as u32);
        let write = client.write(HANDLE, 0, vec![0; CHUNK]);
        async { (read.await.unwrap().len(), write.await.unwrap()) }
    });
    let requests = futures::future::join_all(requests);
    let replies = async {
        for _ in 0..200 {
            match server.recv().await {
                (id, Message::Read(_)) => server.reply(id, Data::from(vec![0; CHUNK])).await,
                (id, _) => server.reply(id, StatusCode::Ok.to_status("")).await,
            }
        }
    };

    let (replies, ()) = timeout(Duration::from_secs(20), async {
        tokio::join!(requests, replies)
    })
    .await
    .expect("no deadlock");
    assert!(replies.iter().all(|(len, ())| *len == CHUNK));
}

/// A read from the stream can return as many bytes as already buffered
#[tokio::test]
async fn reply_of_any_size() {
    let (client, mut server) = Server::connect().await;

    for len in (0..5000).step_by(7).chain(2000..2100) {
        let read = client.read(HANDLE, 0, len as u32);
        let (id, _) = server.recv().await;
        server.reply(id, Data::from(vec![0; len])).await;
        assert_eq!(read.await.unwrap().len(), len);
    }
}

#[tokio::test]
async fn connection_lost() {
    // The connection is lost without reply, in the middle of a length, and in the middle of a reply
    for partial in [b"".as_slice(), b"\0\0", b"\0\0\0\x20partial"] {
        let (client, mut server) = Server::connect().await;

        let stat = client.stat("file");
        server.recv().await;
        server.stream.write_all(partial).await.unwrap();
        drop(server);

        assert!(is_connection_lost(stat.await));
        assert!(is_connection_lost(client.stat("file").await));
    }
}

#[tokio::test]
async fn unexpected_reply_ends_the_session() {
    let (client, mut server) = Server::connect().await;

    let stat = client.stat("file");
    let (id, _) = server.recv().await;
    server.reply(id + 1, Attrs::new()).await;

    assert!(is_connection_lost(stat.await));
}

/// Text printed by a login script is not an SFTP message
#[tokio::test]
async fn handshake_with_text() {
    let (client, mut server) = duplex(1024);
    server.write_all(b"Welcome to this server\n").await.unwrap();

    assert!(is_connection_lost(SftpClient::with_stream(client).await));
}

#[tokio::test]
async fn too_large_requests() {
    let (client, mut server) = Server::connect().await;

    // A write cannot be shortened silently, but a read can
    let write = client.write(HANDLE, 0, vec![0; 256 * 1024]).await;
    assert!(matches!(
        write,
        Err(Error::WireFormat(rusftp::wire::Error::FrameTooLarge))
    ));

    let read = client.read(HANDLE, 0, u32::MAX);
    let (id, message) = server.recv().await;
    let Message::Read(request) = message else {
        panic!("{message:?}");
    };
    let len = request.length as usize;
    server.reply(id, Data::from(vec![0; len])).await;
    assert_eq!(read.await.unwrap().len(), len);
}

#[tokio::test]
async fn buffered_stream() {
    let (client, server) = duplex(1024);
    let (client, mut server) = tokio::join!(
        SftpClient::with_stream(BufStream::new(client)),
        Server::accept(server)
    );
    let client = client.unwrap();

    let stat = client.stat("file");
    let (id, _) = server.recv().await;
    server.reply(id, Attrs::new()).await;
    assert_eq!(stat.await.unwrap(), Attrs::new());
}

#[tokio::test]
async fn abort_fails_pending_requests() {
    let (mut client, mut server) = Server::connect().await;

    let stat = client.stat("file");
    server.recv().await;
    client.abort();

    assert!(is_connection_lost(stat.await));
    client.stop().await;
}

/// Dropped requests are still sent, and `stop` waits for them
#[tokio::test]
async fn stop_waits_for_replies() {
    let (mut client, mut server) = Server::connect().await;

    drop(client.remove("file"));
    let replies = async {
        let (id, message) = server.recv().await;
        assert!(matches!(message, Message::Remove(_)), "{message:?}");
        server.reply(id, StatusCode::Ok.to_status("")).await;
    };
    tokio::join!(client.stop(), replies);
}

#[test]
fn decode_incomplete_or_too_large_frame() {
    use rusftp::{message::Remove, wire::Error};

    let remove = Message::from(Remove {
        path: "file".into(),
    });
    let frame = remove.encode(1).unwrap();
    assert_eq!(Message::decode(&frame).unwrap(), (1, remove));

    for len in 0..frame.len() {
        let err = Message::decode(&frame[..len]).unwrap_err();
        assert_eq!(err.inner, Error::NotEnoughData);
    }

    let err = Message::decode(b"\x7f\xff\xff\xff").unwrap_err();
    assert_eq!(err.inner, Error::FrameTooLarge);
}
