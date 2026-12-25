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

use std::{pin::Pin, task::Poll, task::ready};

use crate::client::close::poll_closing;
use crate::client::{Error, SftpFuture, SftpReply, SftpRequest};
use crate::message::{Data, Handle, Write};

use super::{Completed, File, PendingOperation};

impl File {
    /// Write to a portion of the file.
    ///
    /// Equivalent to:
    ///
    /// ```ignore
    /// async fn write(&self, offset: u64, data: impl Into<Data>) -> Result<(), Error>;
    /// ```
    ///
    /// # Arguments
    ///
    /// * `offset`: Byte offset where the write should start
    /// * `data`: Bytes to be written to the file
    ///
    /// # Cancel safety
    ///
    /// It is safe to cancel the future.
    /// However, the request is actually sent before the future is returned.
    pub fn write(&self, offset: u64, data: impl Into<Data>) -> SftpFuture {
        if let Some(handle) = &self.handle {
            self.client.write(Handle::clone(handle), offset, data)
        } else {
            SftpFuture::Error(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "File was already closed",
            )))
        }
    }
}

impl tokio::io::AsyncWrite for File {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        loop {
            // If the data does not come from `buf`, its write was cancelled, and `buf` is not sent yet
            if let Completed::Write(data) = ready!(self.poll_pending(cx))?
                && buf.starts_with(&data)
                && buf.is_empty() == data.is_empty()
            {
                return Poll::Ready(Ok(data.len()));
            }

            let data = Data::from(&buf[..buf.len().min(32768)]); // write at most 32K
            let write = Write {
                handle: self.open_handle()?,
                offset: self.offset,
                data: data.clone(),
            };
            self.pending = PendingOperation::Write(self.client.request_with(
                write.to_request_message(),
                data,
                |data, msg| <()>::from_reply_message(msg).map(|()| data),
            ));
        }
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        ready!(self.poll_pending(cx))?;
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        self.start_close();
        poll_closing(&mut self.closing, cx).map_err(Into::into)
    }
}
