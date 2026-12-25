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

use bitflags::bitflags;
use bytes::Bytes;
use serde::{Deserialize, Serialize, ser::SerializeTuple};

/// Attributes of a file or a directory.
///
/// The same encoding is used both when returning file attributes
/// from the server and when sending file attributes to the server.
/// When sending it to the server, the flags field specifies which attributes are included,
/// and the server will use default values for the remaining attributes
/// (or will not modify the values of remaining attributes).
/// When receiving attributes from the server,
/// the flags specify which attributes are included in the returned data.
/// The server normally returns all attributes it knows about.
///
/// internal: `SSH_FXP_ATTRS`
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Attrs {
    /// Size of the file (optional)
    pub size: Option<u64>,
    /// Owner of the file (optional)
    pub owner: Option<Owner>,
    /// Permissions of the file (optional)
    pub perms: Option<Permisions>,
    /// Access and Modification time of the file (optional)
    pub time: Option<Time>,
}

impl Attrs {
    pub const fn new() -> Self {
        Self {
            size: None,
            owner: None,
            perms: None,
            time: None,
        }
    }
}

bitflags! {
    /// POSIX permissions
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct Permisions: u32 {
        // Permissions for others
        /// Other eXecutable
        const OX = 0x0001;
        /// Other Writable
        const OW = 0x0002;
        /// Other Readable
        const OR = 0x0004;

        // Permissions for group
        /// Group eXecutable
        const GX = 0x0008;
        /// Group Writable
        const GW = 0x0010;
        /// Group Readable
        const GR = 0x0020;

        // Permissions for user
        /// User eXecutable
        const UX = 0x0040;
        /// User Writable
        const UW = 0x0080;
        /// User Readable
        const UR = 0x0100;

        // Special permissions
        /// Special eXecutable
        const SX = 0x0200;
        /// Special Writable
        const SW = 0x0400;
        /// Special Readable
        const SR = 0x0800;

        // The other bits are the type of the file, see `Permisions::file_type`
        const _ = !0;
    }
}

impl Permisions {
    /// Type of the file
    pub const fn file_type(self) -> FileType {
        FileType(self.bits() & FileType::MASK)
    }
}

/// Type of a file, from the mode bits of its [`Permisions`].
///
/// It is a number and not a set of flags, so it must be compared as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileType(u32);

impl FileType {
    const MASK: u32 = 0xF000;

    /// FIFO (pipe)
    pub const FIFO: Self = Self(0x1000);
    /// Character device
    pub const CHR: Self = Self(0x2000);
    /// Directory
    pub const DIR: Self = Self(0x4000);
    /// Block device
    pub const BLK: Self = Self(0x6000);
    /// Regular file
    pub const REG: Self = Self(0x8000);
    /// Symbolic link
    pub const LNK: Self = Self(0xA000);
    /// UNIX Socket
    pub const SOCK: Self = Self(0xC000);
}

/// Owner information of the file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Owner {
    /// Unix-like ID of the user
    pub uid: u32,
    /// Unix-like ID of the group
    pub gid: u32,
}

/// Time attribute of the file.
///
/// They are represented as seconds from Jan 1, 1970 in UTC.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Time {
    /// Access time
    pub atime: u32,
    /// Modification time
    pub mtime: u32,
}

bitflags! {
    /// Flags indicating which attributes are present in [`Attrs`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[repr(transparent)]
    struct AttrFlags: u32 {
        /// internal: `SSH_FILEXFER_ATTR_SIZE`
        const Size = 0x00000001;
        /// internal: `SSH_FILEXFER_ATTR_UIDGID`
        const Owner = 0x00000002;
        /// internal: `SSH_FILEXFER_ATTR_PERMISSIONS`
        const Perms = 0x00000004;
        /// internal: `SSH_FILEXFER_ATTR_ACMODTIME`
        const Time = 0x00000008;
        /// Vendor specific attributes, which are ignored
        ///
        /// internal: `SSH_FILEXFER_ATTR_EXTENDED`
        const Extended = 0x80000000;
    }
}

impl Serialize for Attrs {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut attr_flags = AttrFlags::empty();

        if self.size.is_some() {
            attr_flags |= AttrFlags::Size;
        }
        if self.owner.is_some() {
            attr_flags |= AttrFlags::Owner;
        }
        if self.perms.is_some() {
            attr_flags |= AttrFlags::Perms;
        }
        if self.time.is_some() {
            attr_flags |= AttrFlags::Time;
        }

        let mut state = serializer.serialize_tuple(5)?;

        state.serialize_element(&attr_flags)?;
        state.serialize_element(&self.size)?;
        state.serialize_element(&self.owner)?;
        state.serialize_element(&self.perms)?;
        state.serialize_element(&self.time)?;

        state.end()
    }
}

macro_rules! next {
    ($seq:expr, $field:expr) => {
        $seq.next_element()?
            .ok_or(serde::de::Error::missing_field($field))?
    };
}

impl<'de> Deserialize<'de> for Attrs {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Attrs;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(
                    formatter,
                    "a flag, a size, an owner pair, a perm flag, a time pair, and extended pairs"
                )
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut attrs = Attrs::default();
                let attr_flags: u32 = next!(seq, "attr_flags");

                let Some(attr_flags) = AttrFlags::from_bits(attr_flags) else {
                    return Err(A::Error::custom("invalid attr"));
                };

                if !(attr_flags & AttrFlags::Size).is_empty() {
                    attrs.size = Some(next!(seq, "attr_size"));
                } else {
                    let () = next!(seq, "attr_size");
                }
                if !(attr_flags & AttrFlags::Owner).is_empty() {
                    attrs.owner = Some(next!(seq, "attr_owner"));
                } else {
                    let () = next!(seq, "attr_owner");
                }
                if !(attr_flags & AttrFlags::Perms).is_empty() {
                    attrs.perms = Some(next!(seq, "attr_perms"));
                } else {
                    let () = next!(seq, "attr_perms");
                }
                if !(attr_flags & AttrFlags::Time).is_empty() {
                    attrs.time = Some(next!(seq, "attr_time"));
                } else {
                    let () = next!(seq, "attr_time");
                }
                if !(attr_flags & AttrFlags::Extended).is_empty() {
                    let _: Vec<(Bytes, Bytes)> = next!(seq, "attr_extended");
                }

                Ok(attrs)
            }
        }

        deserializer.deserialize_tuple(6, Visitor)
    }
}

#[cfg(test)]
mod test {
    use crate::{
        message::test_utils::{ATTRS_VALID, encode_decode, fail_decode},
        wire::{Error, SftpDecoder},
    };

    use super::{Attrs, FileType, Permisions};
    use serde::Deserialize;

    #[test]
    fn encode_success() {
        for (attrs, encoded) in ATTRS_VALID {
            encode_decode(attrs, encoded);
        }
    }

    #[test]
    fn decode_failure() {
        for (_, encoded) in ATTRS_VALID {
            for i in 0..encoded.len() - 1 {
                assert_eq!(fail_decode::<Attrs>(&encoded[..i]), Error::NotEnoughData);
            }
        }

        assert_eq!(
            fail_decode::<Attrs>(b"\0\0\x01\0"),
            Error::Custom("invalid attr".to_string())
        );
    }

    #[test]
    fn extended_attributes_are_ignored() {
        let encoded = b"\x80\0\0\x04\0\0\x81\xa4\0\0\0\x01\0\0\0\x03key\0\0\0\x05value\0\0\0\x2a";
        let mut decoder = SftpDecoder::new(encoded);

        let attrs = Attrs::deserialize(&mut decoder).unwrap();
        assert_eq!(attrs.perms, Some(Permisions::from_bits_retain(0o100644)));
        // What follows the attributes is not affected
        assert_eq!(u32::deserialize(&mut decoder).unwrap(), 42);
    }

    #[test]
    fn file_type_is_not_a_set_of_flags() {
        let link = Permisions::from_bits_retain(0o120777);
        assert_eq!(link.file_type(), FileType::LNK);
        assert_ne!(link.file_type(), FileType::REG);
        assert!(link.contains(Permisions::UR));
    }
}
