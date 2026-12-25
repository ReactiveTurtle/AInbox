//! Integer boundaries shared by Consumer inbox reads, independent of transport/storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InboxWindow {
    after: i64,
    limit: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPagination;

impl InboxWindow {
    pub fn parse(after: i64, limit: i64) -> Result<Self, InvalidPagination> {
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(InvalidPagination);
        }
        Ok(Self { after, limit })
    }

    pub fn after(self) -> i64 {
        self.after
    }

    pub fn limit(self) -> i64 {
        self.limit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InboxEntryId(i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidEntryId;

impl InboxEntryId {
    pub fn parse(id: i64) -> Result<Self, InvalidEntryId> {
        if id < 1 {
            return Err(InvalidEntryId);
        }
        Ok(Self(id))
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_boundaries_do_not_overflow_or_normalize() {
        for after in [0, 1, i64::MAX] {
            for limit in [1, 50, 100] {
                let window = InboxWindow::parse(after, limit).unwrap();
                assert_eq!((window.after(), window.limit()), (after, limit));
            }
        }
        for (after, limit) in [
            (-1, 50),
            (i64::MIN, 50),
            (0, 0),
            (0, -1),
            (0, 101),
            (0, i64::MAX),
        ] {
            assert_eq!(InboxWindow::parse(after, limit), Err(InvalidPagination));
        }
        for id in [i64::MIN, -1, 0] {
            assert_eq!(InboxEntryId::parse(id), Err(InvalidEntryId));
        }
        for id in [1, i64::MAX] {
            assert_eq!(InboxEntryId::parse(id).unwrap().get(), id);
        }
    }
}
