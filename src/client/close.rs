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

use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use crate::client::{Dir, Error, File, SftpClient, SftpFuture};

/// Wait for the CLOSE request on flight, if any, then stop the client.
///
/// The state stays in the closed object, so waiting can be cancelled and resumed.
fn poll_close(
    closing: &mut Option<SftpFuture>,
    client: &mut SftpClient,
    cx: &mut Context<'_>,
) -> Poll<Result<(), Error>> {
    ready!(poll_closing(closing, cx))?;
    pin!(client.stop()).poll(cx).map(Ok)
}

/// Wait for the CLOSE request on flight, if any
pub(super) fn poll_closing(
    closing: &mut Option<SftpFuture>,
    cx: &mut Context<'_>,
) -> Poll<Result<(), Error>> {
    if let Some(pending) = closing {
        let result = ready!(Pin::new(pending).poll(cx));
        *closing = None;
        result?;
    }
    Poll::Ready(Ok(()))
}

impl File {
    /// Check whether the file is closed
    pub fn is_closed(&self) -> bool {
        self.handle.is_none()
    }

    /// Close the remote file.
    ///
    /// Close the remote file if current [`File`] is the last reference to the remote file.
    /// If the file is not the last one reference, or the file has already been closed,
    /// The future will return immediately.
    ///
    /// Closing the file will also stop the underlying sftp client if the client is actually
    /// the last of the SFTP session.
    ///
    /// Pending Read/Write/Seek operation is cancelled, if any.
    ///
    /// # Cancel safety
    ///
    /// The closing request is done before returning the future, including the pending operation.
    /// If the future is dropped before completion, it is safe to call it again
    /// to wait that the file has actually been closed.
    pub fn close(&mut self) -> impl Future<Output = Result<(), Error>> + Send + Sync + '_ {
        self.pending = Default::default();
        self.start_close();
        std::future::poll_fn(|cx| poll_close(&mut self.closing, &mut self.client, cx))
    }

    /// Send the CLOSE request if this is the last reference to the remote file.
    ///
    /// The server can reuse the handle as soon as it is closed, so the file must forget it.
    pub(super) fn start_close(&mut self) {
        if let Some(handle) = self.handle.take().and_then(Arc::into_inner) {
            self.closing = Some(self.client.close(handle));
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        self.start_close();
    }
}

impl Dir {
    /// Check whether the dir is closed
    pub fn is_closed(&self) -> bool {
        self.handle.is_none()
    }

    /// Close the remote directory.
    ///
    /// Equivalent to:
    ///
    /// ```ignore
    /// async fn close(&self) -> Result<(), Error>;
    /// ```
    ///
    /// If the directory has already been closed,
    /// The future will return immediately.
    ///
    /// Closing the directory will also stop the underlying sftp client if the client is actually
    /// the last of the SFTP session.
    ///
    /// Pending Read operation is cancelled, if any.
    ///
    /// # Cancel safety
    ///
    /// The closing request is done before returning the future, including the pending operation.
    /// If the future is dropped before completion, it is safe to call it again
    /// to wait that the directory has actually been closed.
    pub fn close(&mut self) -> impl Future<Output = Result<(), Error>> + Send + Sync + '_ {
        self.buffer = None;
        self.pending = None;
        self.start_close();
        std::future::poll_fn(|cx| poll_close(&mut self.closing, &mut self.client, cx))
    }

    /// Send the CLOSE request.
    ///
    /// The server can reuse the handle as soon as it is closed, so the directory must forget it.
    fn start_close(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.closing = Some(self.client.close(handle));
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        self.start_close();
    }
}
