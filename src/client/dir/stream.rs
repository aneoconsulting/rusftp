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
use std::pin::Pin;
use std::task::{Poll, ready};

use crate::client::Error;
use crate::message::{NameEntry, ReadDir, Status, StatusCode};

use super::Dir;

impl futures::Stream for Dir {
    type Item = Result<NameEntry, Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            // If end of file reached, return None
            let Some(buffer) = &mut this.buffer else {
                return Poll::Ready(None);
            };

            // If still some entries in the buffer, get next
            if let Some(entry) = buffer.0.pop() {
                return Poll::Ready(Some(check_entry(entry)));
            }

            let result = match (&mut this.pending, &this.handle) {
                (Some(pending), _) => ready!(Pin::new(pending).poll(cx)),
                (None, Some(handle)) => {
                    let handle = handle.clone();
                    this.pending = Some(this.client.request(ReadDir { handle }));
                    continue;
                }
                (None, None) => Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "Dir was closed",
                )
                .into()),
            };

            // Polling has finished, resetting pending
            this.pending = None;

            // If the read was successful, the buffer is populated again
            // Stop the iteration otherwise
            this.buffer = None;
            match result {
                Ok(mut entries) => {
                    entries.reverse();
                    this.buffer = Some(entries);
                }
                Err(Error::Sftp(Status {
                    code: StatusCode::Eof,
                    ..
                })) => (),
                Err(err) => return Poll::Ready(Some(Err(err))),
            }
        }
    }
}

/// Refuse the names that would designate a file outside of the directory.
///
/// A malicious server could otherwise make a client write anywhere when it copies the directory.
fn check_entry(entry: NameEntry) -> Result<NameEntry, Error> {
    if entry.filename.contains(&b'/') {
        return Err(StatusCode::BadMessage
            .to_status("Directory entry with a '/' in its name")
            .into());
    }
    Ok(entry)
}
