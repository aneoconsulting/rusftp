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

//! [`File`] module.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
};

use crate::message::{self, Attrs, Handle};
use crate::{
    client::{Error, SftpClient},
    message::Data,
};

use super::SftpFuture;

mod read;
mod seek;
mod write;

/// File accessible remotely with SFTP.
///
/// The file can be cloned, and the cloned file will point
/// to the same remote file, with the same native handle.
///
/// The remote file will be closed when all references to it have been dropped.
///
/// # Position
///
/// The position is tracked by the client, and moves by the length of each read and write.
/// If the file is opened with [`PFlags::APPEND`](crate::message::PFlags::APPEND),
/// the server writes at the end of the file regardless of the position:
/// seek explicitly before reading.
///
/// # Cancel safety
///
/// If a read is cancelled, no data is lost: the next read starts at the same position.
/// If a write is cancelled, its data may still be written, and the next operation waits for it.
/// Writing the same data again right after is a retry: the data is written only once.
#[derive(Debug)]
pub struct File {
    pub(super) client: SftpClient,
    pub(super) handle: Option<Arc<Handle>>,
    offset: u64,
    pub(super) pending: PendingOperation,
    pub(super) closing: Option<SftpFuture>,
}

impl File {
    /// Create a file from a raw [`Handle`].
    ///
    /// The handle must come from `SftpClient::open`.
    ///
    /// The remote file will be closed when the object is dropped.
    ///
    /// # Arguments
    ///
    /// * `handle` - Handle of the open file
    pub fn new(client: SftpClient, handle: Handle) -> Self {
        File {
            client,
            handle: Some(Arc::new(handle)),
            offset: 0,
            pending: PendingOperation::None,
            closing: None,
        }
    }

    /// Create a closed file.
    ///
    /// The file cannot be opened by any means.
    pub const fn new_closed() -> Self {
        File {
            client: SftpClient::new_stopped(),
            handle: None,
            offset: 0,
            pending: PendingOperation::None,
            closing: None,
        }
    }
}

pub static FILE_CLOSED: File = File::new_closed();

impl File {
    /// Read the attributes (metadata) of the file.
    ///
    /// # Cancel safety
    ///
    /// It is safe to cancel the future.
    /// However, the request is actually sent before the future is returned.
    pub fn stat(&self) -> SftpFuture<Attrs> {
        if let Some(handle) = &self.handle {
            self.client.request(message::FStat {
                handle: Handle::clone(handle),
            })
        } else {
            SftpFuture::Error(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "File was already closed",
            )))
        }
    }

    /// Change the attributes (metadata) of the file.
    ///
    /// This request is used for operations such as changing the ownership,
    /// permissions or access times.
    ///
    /// An error will be returned if the specified file system object does not exist
    /// or the user does not have sufficient rights to modify the specified attributes.
    ///
    /// # Arguments
    ///
    /// * `attrs` - New attributes to apply
    pub fn set_stat(&self, attrs: Attrs) -> SftpFuture {
        if let Some(handle) = &self.handle {
            self.client.request(message::FSetStat {
                handle: Handle::clone(handle),
                attrs,
            })
        } else {
            SftpFuture::Error(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "File was already closed",
            )))
        }
    }
}

impl Clone for File {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            handle: self.handle.clone(),
            offset: self.offset,
            pending: PendingOperation::None,
            closing: None,
        }
    }
}

/// Request of a `tokio::io` operation, waiting for its reply.
///
/// It stays in the file when the operation is cancelled, and the next operation completes it.
#[derive(Debug, Default)]
pub(super) enum PendingOperation {
    #[default]
    None,
    /// Data read at the current offset
    Read(SftpFuture<Data>),
    /// New offset
    Seek(SftpFuture<u64, i64>),
    /// Data written at the current offset
    Write(SftpFuture<Data, Data>),
}

/// Result of a completed operation that is still useful once the file is up to date
enum Completed {
    Nothing,
    Read(Result<Data, Error>),
    Write(Data),
}

impl File {
    /// Get the current handle, valid only if the file is not closed
    fn open_handle(&self) -> std::io::Result<Handle> {
        match &self.handle {
            Some(handle) => Ok(Handle::clone(handle)),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "File was closed",
            )),
        }
    }

    /// Complete the pending operation, if any, whatever the operation that started it.
    ///
    /// The errors of a write or a seek are always reported, even if it has been cancelled.
    /// Those of a cancelled read are harmless, so they are left to the caller.
    fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<Result<Completed, Error>> {
        let result = match &mut self.pending {
            PendingOperation::None => Ok(Completed::Nothing),
            PendingOperation::Read(pending) => {
                Ok(Completed::Read(ready!(Pin::new(pending).poll(cx))))
            }
            PendingOperation::Seek(pending) => ready!(Pin::new(pending).poll(cx)).map(|offset| {
                self.offset = offset;
                Completed::Nothing
            }),
            PendingOperation::Write(pending) => ready!(Pin::new(pending).poll(cx)).map(|data| {
                self.offset += data.len() as u64;
                Completed::Write(data)
            }),
        };

        self.pending = PendingOperation::None;
        Poll::Ready(result)
    }
}
