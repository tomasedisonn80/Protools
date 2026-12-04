//! Stable session keys for track groups. Unbanked project files keep their original letters.

use soundcraft_model::{Group, GroupId, Session};
use std::{collections::HashSet, fmt, str::FromStr};

const BANK_PREFIX: &str = "soundcraft.group.bank:";

/// A lowercase letter, optionally preceded by its bank number (`a`, `2a`, `3a`, …).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct GroupKey {
    bank: u32,
    letter: char,
}

impl GroupKey {
    pub fn of(group: &Group) -> Self {
        let bank = group.attributes.iter().find_map(|attr| attr.strip_prefix(BANK_PREFIX)?.parse::<u32>().ok()).filter(|&bank| bank > 1);
        Self { bank: bank.unwrap_or(1), letter: group.letter }
    }

    pub fn is_available(self, session: &Session, group: Option<GroupId>) -> bool {
        // An unchanged legacy key remains valid even if an older version assigned a trailing z twice.
        group.and_then(|id| session.group(id)).is_some_and(|current| Self::of(current) == self)
            || session.groups.iter().all(|assigned| Self::of(assigned) != self)
    }

    pub fn next(session: &Session) -> Self {
        let assigned: HashSet<_> = session.groups.iter().map(Self::of).collect();
        let mut bank = 1;
        loop {
            for letter in (b'a'..=b'z').map(char::from) {
                let key = Self { bank, letter };
                if !assigned.contains(&key) {
                    return key;
                }
            }
            bank += 1;
        }
    }

    pub fn unbanked(self) -> bool {
        self.bank == 1
    }

    pub(crate) fn assign(self, group: &mut Group) {
        group.letter = self.letter;
        group.attributes.retain(|attr| !attr.starts_with(BANK_PREFIX));
        if !self.unbanked() {
            group.attributes.push(format!("{BANK_PREFIX}{}", self.bank));
        }
    }
}

impl fmt::Display for GroupKey {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.unbanked() {
            write!(out, "{}", self.bank)?;
        }
        write!(out, "{}", self.letter)
    }
}

impl FromStr for GroupKey {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (&letter, prefix) = value.as_bytes().split_last().ok_or(())?;
        if !letter.is_ascii_lowercase() || !prefix.iter().all(u8::is_ascii_digit) || prefix.first() == Some(&b'0') {
            return Err(());
        }
        let bank = if prefix.is_empty() { 1 } else { std::str::from_utf8(prefix).map_err(|_| ())?.parse::<u32>().map_err(|_| ())? };
        Ok(Self { bank, letter: char::from(letter) })
    }
}
