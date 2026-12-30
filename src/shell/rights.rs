//! What the Shell lets be done with something that is more than a file, such as This PC on the
//! desktop or a library. File Explorer turns its commands on and off by these.
use windows::Win32::System::SystemServices::{
    SFGAO_CANCOPY, SFGAO_CANDELETE, SFGAO_CANMOVE, SFGAO_CANRENAME, SFGAO_FILESYSTEM, SFGAO_FLAGS,
    SFGAO_HASPROPSHEET,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rights(u32);

impl Rights {
    pub(crate) const ASKED: SFGAO_FLAGS = SFGAO_FLAGS(
        SFGAO_CANCOPY.0
            | SFGAO_CANMOVE.0
            | SFGAO_CANRENAME.0
            | SFGAO_CANDELETE.0
            | SFGAO_HASPROPSHEET.0
            | SFGAO_FILESYSTEM.0,
    );

    pub(crate) fn new(flags: SFGAO_FLAGS) -> Self {
        Self(flags.0 & Self::ASKED.0)
    }
    /// What can be done with both at once.
    pub(crate) fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
    fn has(self, flag: SFGAO_FLAGS) -> bool {
        self.0 & flag.0 != 0
    }
    pub(crate) fn copies(self) -> bool {
        self.has(SFGAO_CANCOPY)
    }
    pub(crate) fn moves(self) -> bool {
        self.has(SFGAO_CANMOVE)
    }
    pub(crate) fn renames(self) -> bool {
        self.has(SFGAO_CANRENAME)
    }
    pub(crate) fn deletes(self) -> bool {
        self.has(SFGAO_CANDELETE)
    }
    pub(crate) fn has_properties(self) -> bool {
        self.has(SFGAO_HASPROPSHEET)
    }
    /// It has a path, and can be compressed.
    pub(crate) fn is_file(self) -> bool {
        self.has(SFGAO_FILESYSTEM)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_can_do_what_each_of_its_places_can() {
        let library = Rights::new(SFGAO_CANCOPY | SFGAO_CANDELETE | SFGAO_CANRENAME);
        let folder = Rights::new(SFGAO_CANCOPY | SFGAO_FILESYSTEM | SFGAO_HASPROPSHEET);
        let both = library.and(folder);
        assert!(both.copies());
        assert!(!both.deletes() && !both.renames() && !both.is_file());
        assert_eq!(Rights::default().and(folder), Rights::default());
    }
}
