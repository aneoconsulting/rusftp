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

//! SFTP client module.
//!
//! See [`SftpClient`]

use std::sync::Arc;

use futures::future::{Either, select};
use russh::ChannelStream;
use russh::{Channel, ChannelMsg, client::Msg};
use tokio::io::AsyncWrite;
use tokio::task::JoinHandle;
use tokio::{io::AsyncRead, sync::mpsc};

use crate::message::{Init, Message, StatusCode, Version};

mod close;
mod commands;
mod dir;
mod error;
mod file;
mod receiver;
mod request;
mod stop;

pub use dir::{DIR_CLOSED, Dir};
pub use error::Error;
pub use file::{FILE_CLOSED, File};
pub use request::{SftpFuture, SftpReply, SftpRequest};

/// SFTP client
///
/// # Example
///
/// ```no_run
/// # use std::sync::Arc;
/// # struct ClientHandler;
/// #
/// # impl russh::client::Handler for ClientHandler {
/// #    type Error = russh::Error;
/// #    // ...
/// # }
/// #
/// # async fn dummy() -> Result<(), Box<dyn std::error::Error>> {
/// // Create ssh client
/// let mut config = russh::client::Config::default();
/// // Without this, sequential reads are much slower
/// config.nodelay = true;
/// let mut ssh = russh::client::connect(Arc::new(config), ("localhost", 2222), ClientHandler).await?;
/// if !ssh.authenticate_password("user", "pass").await?.success() {
///     return Err("authentication failed".into());
/// }
///
/// // Create SFTP client
/// let sftp = rusftp::client::SftpClient::new(&ssh).await?;
/// println!("stat '.': {:?}", sftp.stat(".").await?);
/// # Ok(())
/// # }
/// ```
#[derive(Default, Clone)]
pub struct SftpClient {
    commands: Option<mpsc::UnboundedSender<receiver::Request>>,
    request_processor: Option<Arc<JoinHandle<()>>>,
}

pub static SFTP_CLIENT_STOPPED: SftpClient = SftpClient::new_stopped();

impl SftpClient {
    /// Creates a stopped client.
    /// This client cannot be opened.
    pub const fn new_stopped() -> Self {
        Self {
            commands: None,
            request_processor: None,
        }
    }

    /// Creates a new client from a ssh connection.
    ///
    /// `ssh` can be a [`russh::Channel<Msg>`]
    /// or a [`russh::client::Handler`].
    /// In case of the handler, it can be moved or borrowed.
    pub async fn new<T: IntoSftpStream>(ssh: T) -> Result<Self, Error> {
        Self::with_stream(ssh.into_sftp_stream().await?).await
    }

    /// Creates a new client from a stream ([`AsyncRead`] + [`AsyncWrite`]).
    pub async fn with_stream(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let (receiver, commands) = receiver::Receiver::new(stream);
        let mut client = Self {
            commands: Some(commands),
            request_processor: None,
        };

        // The session runs in place during the handshake, so it ends if the handshake is cancelled
        let init = client.request(Message::Init(Init {
            version: 3,
            extensions: Default::default(),
        }));
        let (version, session) = match select(init, Box::pin(receiver.run())).await {
            Either::Left((version, session)) => (version?, session),
            // The session has failed, and the request has been answered with the reason
            Either::Right(((), init)) => {
                init.await?;
                return Err(Error::connection_lost("no handshake"));
            }
        };

        match version {
            Message::Version(Version { version: 3, .. }) => (),
            Message::Version(_) => {
                return Err(StatusCode::BadMessage
                    .to_status("Invalid sftp version")
                    .into());
            }
            _ => {
                return Err(StatusCode::BadMessage.to_status("Bad SFTP init").into());
            }
        }

        client.request_processor = Some(Arc::new(tokio::spawn(session)));
        Ok(client)
    }
}

impl std::fmt::Debug for SftpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SftpClient")
    }
}

/// Convert the object to a SSH channel
pub trait IntoSftpStream {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static;
    fn into_sftp_stream(self) -> impl Future<Output = Result<Self::Stream, Error>> + Send;
}

impl IntoSftpStream for ChannelStream<Msg> {
    type Stream = ChannelStream<Msg>;
    async fn into_sftp_stream(self) -> Result<Self::Stream, Error> {
        Ok(self)
    }
}

impl IntoSftpStream for Channel<Msg> {
    type Stream = ChannelStream<Msg>;
    async fn into_sftp_stream(self) -> Result<Self::Stream, Error> {
        // The channel must be closed if the subsystem is refused, or if the future is dropped
        let mut guard = CloseOnDrop(Some(self));
        let channel = guard.0.as_mut().expect("the channel is still there");

        channel.request_subsystem(true, "sftp").await?;

        // `ChannelStream` ignores the refusal, so the answer must be read before
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => return Err(russh::Error::RequestDenied.into()),
                Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                    return Err(russh::Error::Disconnect.into());
                }
                Some(_) => (),
            }
        }

        let channel = guard.0.take().expect("the channel is still there");
        Ok(channel.into_stream())
    }
}

/// Close the channel when dropped: `ChannelStream` does it, but `Channel` does not
struct CloseOnDrop(Option<Channel<Msg>>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        drop(self.0.take().map(Channel::into_stream));
    }
}

impl<H: russh::client::Handler> IntoSftpStream for &russh::client::Handle<H> {
    type Stream = ChannelStream<Msg>;
    async fn into_sftp_stream(self) -> Result<Self::Stream, Error> {
        self.channel_open_session().await?.into_sftp_stream().await
    }
}

impl<H: russh::client::Handler> IntoSftpStream for russh::client::Handle<H> {
    type Stream = ChannelStream<Msg>;
    async fn into_sftp_stream(self) -> Result<Self::Stream, Error> {
        (&self).into_sftp_stream().await
    }
}
