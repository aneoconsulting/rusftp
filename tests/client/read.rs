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
use rusftp::client::{Error, File};
use rusftp::message::{Data, Handle, Read, StatusCode};

use crate::server::Server;

const HANDLE: Handle = Handle(Bytes::from_static(b"handle"));

/// `File::read` goes through `SftpClient::read`, so this covers both
#[tokio::test]
async fn read_returns_data() {
    let (client, mut server) = Server::connect().await;

    let read = File::new(client, HANDLE).read(3, 10);
    let (id, message) = server.recv().await;
    let expected = Read {
        handle: HANDLE,
        offset: 3,
        length: 10,
    };
    assert_eq!(message, expected.into());
    server.reply(id, Data::from("content")).await;

    assert_eq!(read.await.unwrap(), "content");
}

#[tokio::test]
async fn read_returns_status() {
    let (client, mut server) = Server::connect().await;

    let read = client.read(HANDLE, 3, 10);
    let (id, _) = server.recv().await;
    server.reply(id, StatusCode::Eof.to_status("")).await;

    let result = read.await;
    assert!(
        matches!(&result, Err(Error::Sftp(status)) if status.code == StatusCode::Eof),
        "{result:?}"
    );
}
