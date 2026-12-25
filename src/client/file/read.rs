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

use std::task::{Poll, ready};

use bytes::Bytes;

use crate::client::{Error, SftpFuture};
use crate::message::{Handle, Read, Status, StatusCode};

use super::{Completed, File, PendingOperation};

impl File {
    /// Read a portion of the file.
    ///
    /// Equivalent to:
    ///
    /// ```ignore
    /// async fn read(&self, offset: u64, length: u32) -> Result<Bytes, Error>;
    /// ```
    ///
    /// # Arguments
    ///
    /// * `offset`: Byte offset where the read should start
    /// * `length`: Number of bytes to read
    ///
    /// # Cancel safety
    ///
    /// It is safe to cancel the future.
    /// However, the request is actually sent before the future is returned.
    pub fn read(&self, offset: u64, length: u32) -> SftpFuture<Bytes> {
        if let Some(handle) = &self.handle {
            self.client.read(Handle::clone(handle), offset, length)
        } else {
            SftpFuture::Error(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "File was already closed",
            )))
        }
    }
}

impl tokio::io::AsyncRead for File {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::result::Result<(), std::io::Error>> {
        loop {
            match ready!(self.poll_pending(cx))? {
                Completed::Read(Ok(data)) => {
                    // The request can come from a cancelled read with a larger buffer.
                    // What does not fit will be read again.
                    let length = data.len().min(buf.remaining());
                    buf.put_slice(&data[..length]);
                    self.offset += length as u64;
                    return Poll::Ready(Ok(()));
                }
                Completed::Read(Err(Error::Sftp(Status {
                    code: StatusCode::Eof,
                    ..
                }))) => return Poll::Ready(Ok(())),
                Completed::Read(Err(err)) => return Poll::Ready(Err(err.into())),
                Completed::Nothing | Completed::Write(_) => (),
            }

            self.pending = PendingOperation::Read(self.client.request(Read {
                handle: self.open_handle()?,
                offset: self.offset,
                length: buf.remaining().min(32768) as u32, // read at most 32K
            }));
        }
    }
}
