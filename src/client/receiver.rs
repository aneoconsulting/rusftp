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

use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, ready};

use bytes::{Buf, Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::client::Error;
use crate::message::{Close, LENGTH_SIZE, Message, Status, frame_end};

/// Minimum size of a read from the stream
const MIN_READ: usize = 1024;

pub struct Request(pub(super) Message, pub(super) oneshot::Sender<Reply>);

/// Reply to a request.
///
/// The server keeps a handle open until it is closed,
/// so a reply that is dropped before it is taken closes the handle it contains.
pub struct Reply {
    result: Result<Message, Error>,
    commands: mpsc::WeakUnboundedSender<Request>,
}

impl Reply {
    /// Take the content of the reply. The caller becomes responsible for its handle, if any.
    pub(super) fn into_result(mut self) -> Result<Message, Error> {
        std::mem::replace(&mut self.result, Ok(Status::default().into()))
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        // Without any client left, the session ends, and the server closes the handles by itself
        if let Ok(Message::Handle(handle)) = &mut self.result
            && let Some(commands) = self.commands.upgrade()
        {
            let handle = std::mem::take(handle);
            _ = commands.send(Request(Close { handle }.into(), oneshot::channel().0));
        }
    }
}

pub(super) struct Receiver<S> {
    onflight: HashMap<u32, oneshot::Sender<Reply>>,
    next_id: u32,
    commands: mpsc::UnboundedReceiver<Request>,
    /// Used by the replies
    weak_commands: mpsc::WeakUnboundedSender<Request>,
    stream: S,
    /// Part of the current request that is not written yet
    sending: Bytes,
    /// Data read from the stream that is not decoded yet
    received: BytesMut,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Receiver<S> {
    /// Create a new receiver
    pub(super) fn new(stream: S) -> (Self, mpsc::UnboundedSender<Request>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                onflight: HashMap::new(),
                // `Version` replies are decoded with the id 0, and `Init` is the first request
                next_id: 0,
                commands: rx,
                weak_commands: tx.downgrade(),
                stream,
                sending: Bytes::new(),
                received: BytesMut::new(),
            },
            tx,
        )
    }

    /// Run a receiver until no more commands can be sent and all have been answered,
    /// or until the session fails
    pub(super) async fn run(mut self) {
        log::debug!("Start SFTP client");

        match poll_fn(|cx| self.poll_session(cx)).await {
            Ok(()) => {
                if let Err(err) = self.stream.shutdown().await {
                    log::warn!("Error while closing SSH channel: {err:?}");
                }
            }
            Err(err) => {
                log::debug!("SFTP session failed: {err:?}");
                for (id, tx) in std::mem::take(&mut self.onflight) {
                    self.respond(id, tx, Err(Error::connection_lost(&err)));
                }
            }
        }

        log::debug!("SFTP client stopped");
    }

    /// Exchange messages in both directions, none of them waiting for the other.
    ///
    /// Any error is final: the position in the stream is not reliable anymore.
    fn poll_session(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
        let sent = self.poll_send(cx)?;
        self.receive(cx)?;

        if self.onflight.is_empty() {
            sent.map(Ok)
        } else {
            Poll::Pending
        }
    }

    /// Send the requests, until no more can be sent
    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Error>> {
        loop {
            while !self.sending.is_empty() {
                match ready!(Pin::new(&mut self.stream).poll_write(cx, &self.sending))? {
                    0 => {
                        return Poll::Ready(Err(std::io::Error::from(
                            std::io::ErrorKind::WriteZero,
                        )
                        .into()));
                    }
                    len => self.sending.advance(len),
                }
            }

            let command = self.commands.poll_recv(cx);
            let Poll::Ready(Some(Request(message, tx))) = command else {
                ready!(Pin::new(&mut self.stream).poll_flush(cx))?;
                return command.map(|_| Ok(()));
            };

            let id = self.next_id;
            self.next_id = id.wrapping_add(1);
            log::trace!("Request #{id}: {:?}", message.kind());

            match message.encode(id) {
                Ok(frame) => {
                    self.sending = frame;
                    self.onflight.insert(id, tx);
                }
                Err(err) => self.respond(id, tx, Err(err.into())),
            }
        }
    }

    /// Handle all the replies that are available
    fn receive(&mut self, cx: &mut Context<'_>) -> Result<(), Error> {
        loop {
            let end = frame_end(&self.received)?;
            if self.received.len() >= end {
                let frame = self.received.split_to(end).freeze();
                self.dispatch(&frame[LENGTH_SIZE..])?;
                continue;
            }

            self.received
                .reserve((end - self.received.len()).max(MIN_READ));
            match pin!(self.stream.read_buf(&mut self.received)).poll(cx)? {
                Poll::Ready(0) => {
                    return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
                }
                Poll::Ready(_) => (),
                Poll::Pending => return Ok(()),
            }
        }
    }

    /// Give a reply to its request
    fn dispatch(&mut self, frame: &[u8]) -> Result<(), Error> {
        let (id, response) = match Message::decode_raw(frame) {
            Ok((id, message)) => (Some(id), Ok(message)),
            Err(err) => (err.id, Err(err.into())),
        };

        let Some((id, tx)) = id.and_then(|id| self.onflight.remove_entry(&id)) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Received a reply without a matching request",
            )
            .into());
        };

        self.respond(id, tx, response);
        Ok(())
    }

    /// Answer a request. The content is never logged, as it can be confidential.
    fn respond(&self, id: u32, tx: oneshot::Sender<Reply>, result: Result<Message, Error>) {
        log::trace!("Response #{id}: {:?}", result.as_ref().map(Message::kind));
        let reply = Reply {
            result,
            commands: self.weak_commands.clone(),
        };
        if tx.send(reply).is_err() {
            log::debug!("Response #{id} ignored: its request was dropped");
        }
    }
}
