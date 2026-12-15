//! The three measured compute programs share a table offset and optional
//! split-dispatch base. Cache the packing plan on the pipeline, never a
//! descriptor, title address, slot generation or resource mapping.
use super::{Arg, HostList, RootType, Sent};
use crate::cardzones::opt71::Binding;
use larp_shader::emit::{USER_GROUP_BASE, UserData};

const TABLE: UserData = UserData {
    index: 4,
    slot: 0,
    root: RootType::Table,
    dword: 0,
};
const BASE: UserData = UserData {
    index: 5,
    slot: 0,
    root: RootType::Other(USER_GROUP_BASE),
    dword: 0,
};

pub(crate) fn matches(hash: &str, words: &[UserData]) -> bool {
    match hash {
        "f8425d3c03df62a0" => words == [TABLE],
        "7de0f9db96ddd295" | "3d65925d7cd4a39a" => words == [TABLE, BASE],
        _ => false,
    }
}

// USER_GROUP_BASE is zero at bind. Split dispatches still issue all base
// changes and restore zero through Sent::compute_word. Padding is initialized
// even on a reused root signature previously bound to a different program.
#[inline]
fn packed(offset: u32) -> [u32; 8] {
    [0, 0, 0, 0, offset, 0, 0, 0]
}

impl Sent {
    /// Predict the two existing Sent decisions from the actual host-list
    /// state after signature/heap invalidation. Shared by A and B.
    pub(super) fn binding71(
        &self,
        mut b: Binding,
        offset: u32,
        view: u64,
        planned: bool,
    ) -> Binding {
        b.constants = !self.had[1]
            .first()
            .is_some_and(|h| h.kind == Arg::Constants as u8 && h.words == packed(offset));
        b.table = !self.had[1]
            .get(1)
            .is_some_and(|h| h.kind == Arg::Table as u8 && h.value == view);
        b.planned = planned;
        b
    }

    /// # Safety
    /// An open compute list with an eight-word parameter 0 and a single
    /// t252 table at parameter 1. The current table list lives through use.
    #[inline]
    pub(super) unsafe fn compact73(&mut self, list: &HostList, offset: u32, view: u64) {
        // SAFETY: same calls and order as the general path. Retain Sent's
        // invalidation, span narrowing, statistics and suppression of equals.
        unsafe {
            self.constants(list, true, 0, &packed(offset));
            self.set(list, true, 1, Arg::Table, view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt73_rejects_unknown_words_and_programs() {
        assert!(matches("f8425d3c03df62a0", &[TABLE]));
        for key in ["7de0f9db96ddd295", "3d65925d7cd4a39a"] {
            assert!(matches(key, &[TABLE, BASE]));
            assert!(!matches(key, &[TABLE]));
            assert!(!matches(key, &[TABLE, BASE, TABLE]));
            assert!(!matches(key, &[UserData { slot: 1, ..TABLE }, BASE]));
            assert!(!matches(key, &[TABLE, UserData { index: 6, ..BASE }]));
        }
        assert!(!matches("0000000000000000", &[TABLE]));
        assert!(!matches("f8425d3c03df62a0", &[TABLE, BASE]));
    }

    #[test]
    fn opt73_matches_general_word_plan_including_padding_and_base() {
        for words in [&[TABLE][..], &[TABLE, BASE]] {
            for offset in [0, 8, 440, u32::MAX - 7] {
                let mut reference = [0; 8];
                for w in words {
                    reference[w.index as usize] = match w.root {
                        RootType::Table => offset,
                        RootType::Other(USER_GROUP_BASE) => 0,
                        _ => unreachable!(),
                    };
                }
                assert_eq!(packed(offset), reference);
            }
        }
    }

    #[test]
    fn opt73_reuses_only_live_compute_parameters() {
        let mut sent = Sent::default();
        let check = |sent: &Sent, offset, view| {
            let b = sent.binding71(Binding::default(), offset, view, true);
            (b.constants, b.table)
        };
        sent.update_constants(false, 0, &packed(128));
        assert_eq!(check(&sent, 128, 256), (true, true));
        assert_eq!(sent.update_constants(true, 0, &packed(128)), 0..8);
        let table = sent.at(true, 1);
        table.kind = Arg::Table as u8;
        table.value = 256;
        assert_eq!(check(&sent, 128, 256), (false, false));
        assert_eq!(check(&sent, 128, 512), (false, true));
        assert_eq!(check(&sent, 136, 256), (true, false));
        assert_eq!(sent.update_constants(true, 0, &packed(136)), 4..5);
        sent.update_compute_word(0, 5, 65535);
        assert_eq!(check(&sent, 136, 256), (true, false));
        assert_eq!(sent.update_constants(true, 0, &packed(136)), 5..6);
        sent.forget(true, 1);
        assert_eq!(check(&sent, 136, 256), (false, true));
        sent.begin(true);
        assert_eq!(check(&sent, 136, 256), (true, true));
    }
}
