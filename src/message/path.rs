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

use std::{
    borrow::{Borrow, Cow},
    ops::Deref,
    str::Utf8Error,
};

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::utils::IntoBytes;

/// Path component on the remote server.
///
/// It can be a path relative to the current work directory on the remote server,
/// or it can be an absolute path.
///
/// It is not always valid UTF-8, as file names are arbitrary bytes on most servers.
#[derive(Default, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "Bytes")]
pub struct Path(pub Vec<u8>);

impl Path {
    /// Get the path as a string, if it is valid UTF-8
    pub fn to_str(&self) -> Result<&str, Utf8Error> {
        std::str::from_utf8(self)
    }

    /// Get the path as a string, whose invalid characters are replaced.
    ///
    /// The result may not designate the same file.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self)
    }
}

impl Serialize for Path {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // No server can have such a file, and OpenSSH ends the session if it receives one
        if self.contains(&0) {
            return Err(serde::ser::Error::custom("path contains a NUL byte"));
        }
        serializer.serialize_bytes(self)
    }
}

impl std::fmt::Debug for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Path(\"{}\")", self.escape_ascii())
    }
}

impl std::fmt::Display for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.to_string_lossy().fmt(f)
    }
}

/*
 * Conversion
 */
impl<T: IntoBytes> From<T> for Path {
    fn from(value: T) -> Self {
        Path(value.into_bytes().into())
    }
}

impl Deref for Path {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<[u8]> for Path {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl Borrow<[u8]> for Path {
    fn borrow(&self) -> &[u8] {
        self
    }
}

/*
 * Append
 */
impl<T: AsRef<[u8]>> std::ops::DivAssign<T> for Path {
    fn div_assign(&mut self, rhs: T) {
        let rhs = rhs.as_ref();

        if rhs.starts_with(b"/") {
            self.0.clear();
        } else if !rhs.is_empty() && !self.is_empty() && !self.ends_with(b"/") {
            self.0.push(b'/');
        }
        self.0.extend_from_slice(rhs);
    }
}

impl<T> std::ops::Div<T> for Path
where
    Path: std::ops::DivAssign<T>,
{
    type Output = Path;

    fn div(mut self, rhs: T) -> Self::Output {
        self /= rhs;
        self
    }
}

#[cfg(test)]
mod test {
    use crate::message::test_utils::{BYTES_INVALID, encode_decode, fail_decode, paths_valid};

    use super::Path;
    use crate::message::{Message, Stat};

    #[test]
    fn encode_success() {
        for (bytes, encoded) in paths_valid() {
            encode_decode(Path::from(bytes), encoded);
        }
    }

    #[test]
    fn decode_failure() {
        for (bytes, expected) in BYTES_INVALID {
            assert_eq!(fail_decode::<Path>(bytes), expected);
        }
    }

    #[test]
    fn not_utf8() {
        let path = Path::from(b"caf\xe9".as_slice());
        encode_decode(path.clone(), b"\0\0\0\x04caf\xe9");

        assert!(path.to_str().is_err());
        assert_eq!(path.to_string(), "caf\u{fffd}");
        assert_eq!(format!("{path:?}"), r#"Path("caf\xe9")"#);
    }

    #[test]
    fn nul_is_refused() {
        let stat = Message::from(Stat {
            path: "a\0b".into(),
        });
        assert!(stat.encode(0).is_err());
    }

    #[test]
    fn path_concatenation() {
        assert_eq!(Path::from("abc"), Path::from("abc") / "");
        assert_eq!(Path::from("abc/"), Path::from("abc/") / "");
        assert_eq!(Path::from("def"), Path::from("") / "def");
        assert_eq!(Path::from("/def"), Path::from("/") / "def");
        assert_eq!(Path::from("abc/def"), Path::from("abc") / "def");
        assert_eq!(Path::from("abc/def"), Path::from("abc/") / "def");
        assert_eq!(Path::from("/def"), Path::from("abc") / "/def");
        assert_eq!(Path::from("/def"), Path::from("abc/") / "/def");

        assert_eq!(Path::from("abc"), Path::from("abc") / String::from(""));
        assert_eq!(Path::from("abc/"), Path::from("abc/") / String::from(""));
        assert_eq!(Path::from("def"), Path::from("") / String::from("def"));
        assert_eq!(Path::from("/def"), Path::from("/") / String::from("def"));
        assert_eq!(
            Path::from("abc/def"),
            Path::from("abc") / String::from("def")
        );
        assert_eq!(
            Path::from("abc/def"),
            Path::from("abc/") / String::from("def")
        );
        assert_eq!(Path::from("/def"), Path::from("abc") / String::from("/def"));
        assert_eq!(
            Path::from("/def"),
            Path::from("abc/") / String::from("/def")
        );

        assert_eq!(Path::from("abc"), Path::from("abc") / Path::from(""));
        assert_eq!(Path::from("abc/"), Path::from("abc/") / Path::from(""));
        assert_eq!(Path::from("def"), Path::from("") / Path::from("def"));
        assert_eq!(Path::from("/def"), Path::from("/") / Path::from("def"));
        assert_eq!(Path::from("abc/def"), Path::from("abc") / Path::from("def"));
        assert_eq!(
            Path::from("abc/def"),
            Path::from("abc/") / Path::from("def")
        );
        assert_eq!(Path::from("/def"), Path::from("abc") / Path::from("/def"));
        assert_eq!(Path::from("/def"), Path::from("abc/") / Path::from("/def"));
    }
}
