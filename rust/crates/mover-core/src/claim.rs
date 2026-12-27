//! Versioned observations bound to a protected local claim namespace.
//! Numeric identities alone are never authorization to adopt foreign files.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectIdentity {
    /// None means unavailable/legacy: conservative dev/inode matching.
    pub birth_time: Option<(i64, u32)>,
    pub device: u64,
    pub inode: u64,
    pub uid: u32,
    pub size: u64,
    pub modified_seconds: i64,
    pub modified_nanos: u64,
    pub links: u64,
}

impl ObjectIdentity {
    pub fn encode(&self) -> String {
        let legacy = format!(
            "1:{}:{}:{}:{}:{}:{}:{}",
            self.device,
            self.inode,
            self.uid,
            self.size,
            self.modified_seconds,
            self.modified_nanos,
            self.links
        );
        match self.birth_time {
            None => legacy,
            Some((seconds, nanos)) => format!("2:{}:{seconds}:{nanos}", &legacy[2..]),
        }
    }
    pub fn same_object_observation(&self, other: &Self) -> bool {
        let mut a = self.clone();
        let mut b = other.clone();
        let birth_matches = match (a.birth_time, b.birth_time) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        a.birth_time = None;
        b.birth_time = None;
        a == b && birth_matches
    }
    pub fn decode(value: &str) -> Option<Self> {
        let parts: Vec<_> = value.split(':').collect();
        if !((parts.len() == 8 && parts[0] == "1") || (parts.len() == 10 && parts[0] == "2")) {
            return None;
        }
        let result = Self {
            birth_time: if parts[0] == "2" {
                Some((parts[8].parse().ok()?, parts[9].parse().ok()?))
            } else {
                None
            },
            device: parts[1].parse().ok()?,
            inode: parts[2].parse().ok()?,
            uid: parts[3].parse().ok()?,
            size: parts[4].parse().ok()?,
            modified_seconds: parts[5].parse().ok()?,
            modified_nanos: parts[6].parse().ok()?,
            links: parts[7].parse().ok()?,
        };
        (result.modified_nanos < 1_000_000_000
            && result.birth_time.is_none_or(|(_, n)| n < 1_000_000_000)
            && result.encode() == value)
            .then_some(result)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimIntent {
    pub job_id: i64,
    pub file_index: usize,
    pub root_path: String,
    pub source_name: String,
    /// Exclusive directory below the administrator-provisioned .file-mover.
    pub private_name: String,
    pub root: ObjectIdentity,
    pub parent: ObjectIdentity,
    pub area: ObjectIdentity,
    pub source: ObjectIdentity,
}

#[cfg(test)]
mod birth_tests {
    use super::*;
    #[test]
    fn legacy_and_birth_identity_round_trip_and_fallback_are_explicit() {
        let legacy = "1:1:2:1000:7:1:0:1";
        let old = ObjectIdentity::decode(legacy).unwrap();
        assert_eq!(old.birth_time, None);
        assert_eq!(old.encode(), legacy);
        let mut known = old.clone();
        known.birth_time = Some((100, 123));
        assert_eq!(ObjectIdentity::decode(&known.encode()), Some(known.clone()));
        assert!(old.same_object_observation(&known));
        let mut reused = known.clone();
        reused.birth_time = Some((101, 123));
        assert!(!known.same_object_observation(&reused));
        assert!(ObjectIdentity::decode("2:1:2:1000:7:1:0:1:100:1000000000").is_none());
    }
}
