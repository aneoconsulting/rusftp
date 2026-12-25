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

use bytes::Bytes;
use rusftp::client::Error;
use rusftp::message::{ExtendedReply, Message, PFlags, StatusCode};

use crate::server::Server;

#[tokio::test]
async fn extended_replies() {
    let (client, mut server) = Server::connect().await;
    let data = Bytes::from_static(b"data");

    for (reply, expected) in [
        (ExtendedReply { data: data.clone() }.into(), Some(data)),
        (StatusCode::Ok.to_status("").into(), Some(Bytes::new())),
        (StatusCode::OpUnsupported.to_status("").into(), None),
    ] {
        let extended = client.extended("fsync@openssh.com", "");
        let (id, _) = server.recv().await;
        server.reply::<Message>(id, reply).await;

        match extended.await {
            Err(Error::Sftp(status)) => {
                assert_eq!(status.code, StatusCode::OpUnsupported);
                assert_eq!(expected, None);
            }
            result => assert_eq!(Some(result.unwrap()), expected),
        }
    }
}

#[tokio::test]
async fn open_requests_read_access() {
    let (client, mut server) = Server::connect().await;

    drop(client.open("file"));
    let (_, message) = server.recv().await;
    assert!(
        matches!(&message, Message::Open(open) if open.pflags == PFlags::READ),
        "{message:?}"
    );
}

#[tokio::test]
async fn symlink_sends_the_target_first() {
    let (client, mut server) = Server::connect().await;

    drop(client.symlink("link", "target"));
    let (id, message) = server.recv().await;
    let frame = message.encode(id).unwrap();
    assert!(frame.ends_with(b"\0\0\0\x06target\0\0\0\x04link"));
}
