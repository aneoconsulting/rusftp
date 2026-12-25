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

//! Test of the client through a real SSH session, with the enabled crypto backend.

use std::sync::Arc;

use rusftp::client::SftpClient;
use rusftp::message::{Attrs, Message};
use rusftp::russh::{
    self, Channel, ChannelId,
    client::connect_stream,
    keys::{PublicKeyOrCertificate, ssh_key::private::Ed25519Keypair},
    server::{Auth, ChannelOpenHandle, Msg, Session, run_stream},
};

use crate::server::Server;

struct ClientHandler;

impl russh::client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, _: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// SSH server that answers a single `stat` on its SFTP channel
#[derive(Default)]
struct ServerHandler {
    channel: Option<Channel<Msg>>,
}

impl russh::server::Handler for ServerHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(name, "sftp");
        session.channel_success(id)?;

        let channel = self.channel.take().expect("an open channel");
        tokio::spawn(async move {
            let mut server = Server::accept(channel.into_stream()).await;
            let (id, message) = server.recv().await;
            assert!(matches!(message, Message::Stat(_)), "{message:?}");
            server.reply(id, attrs()).await;
        });
        Ok(())
    }
}

fn attrs() -> Attrs {
    Attrs {
        size: Some(42),
        ..Attrs::new()
    }
}

#[tokio::test]
async fn stat_over_ssh() {
    let mut config = russh::server::Config::default();
    config.keys.push(Ed25519Keypair::from_seed(&[1; 32]).into());
    let (client, server) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let session = run_stream(Arc::new(config), server, ServerHandler::default()).await;
        session.expect("a valid SSH handshake").await
    });

    let mut ssh = connect_stream(Default::default(), client, ClientHandler)
        .await
        .unwrap();
    assert!(
        ssh.authenticate_password("user", "pass")
            .await
            .unwrap()
            .success()
    );

    let sftp = SftpClient::new(&ssh).await.unwrap();
    assert_eq!(sftp.stat("file").await.unwrap(), attrs());
}
