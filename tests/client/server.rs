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

//! Scripted SFTP server: each test decides what is replied, and when.

use rusftp::client::SftpClient;
use rusftp::message::{Close, Handle, Message, StatusCode, Version};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};

pub struct Server<S> {
    pub stream: S,
}

impl Server<DuplexStream> {
    /// Connect a client to a new server through an in-memory stream
    pub async fn connect() -> (SftpClient, Self) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (client, server) = tokio::join!(SftpClient::with_stream(client), Self::accept(server));
        (client.expect("the handshake should succeed"), server)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Server<S> {
    /// Answer the handshake of a client
    pub async fn accept(stream: S) -> Self {
        let mut server = Self { stream };
        let (id, init) = server.recv().await;
        assert!(matches!(init, Message::Init(_)), "{init:?}");
        let version = Version {
            version: 3,
            extensions: Default::default(),
        };
        server.reply(id, version).await;
        server
    }

    /// Receive the next request, and its id
    pub async fn recv(&mut self) -> (u32, Message) {
        let length = self.stream.read_u32().await.expect("a request");
        let mut frame = vec![0; length as usize];
        self.stream.read_exact(&mut frame).await.expect("a frame");
        Message::decode_raw(&frame).expect("a valid request")
    }

    /// Receive the next request and check that it closes `handle`
    pub async fn recv_close(&mut self, handle: Handle) -> u32 {
        let (id, message) = self.recv().await;
        assert_eq!(message, Close { handle }.into());
        id
    }

    /// Check that the client sends nothing more
    pub async fn finish(mut self) {
        let mut rest = Vec::new();
        self.stream.read_to_end(&mut rest).await.expect("the end");
        assert!(rest.is_empty(), "{rest:?}");
    }

    /// Reply with a successful status to the request `id`
    pub async fn reply_ok(&mut self, id: u32) {
        self.reply(id, StatusCode::Ok.to_status("")).await;
    }

    /// Reply to the request `id`
    pub async fn reply<M: Into<Message>>(&mut self, id: u32, message: M) {
        let frame = message.into().encode(id).expect("a valid reply");
        self.stream.write_all(&frame).await.expect("a client");
    }
}
