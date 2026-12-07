//! Deterministic property and fuzz tests for Linux `/proc/self/mountinfo` parsing.

use std::path::Path;

use vaeljs_std::linux::mounts::{
    MAX_MOUNT_ENTRIES, find_mount_in, parse_mountinfo, unescape_mountinfo_field,
};

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        let upper_u64 = u64::try_from(upper).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % upper_u64).unwrap_or(0)
    }

    fn next_byte(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }
}

const MOUNTINFO_SEEDS: &[&str] = &[
    "22 1 0:21 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw\n",
    "30 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n45 30 0:39 / /var/my\\040dir\\011tab\\134slash rw,nosuid - tmpfs tmpfs rw,size=1024k\n",
    "88 30 0:55 / /mnt/empty-src rw - tmpfs  rw\n",
    "91 30 0:56 /sub /mnt/bind ro master:2 shared:3 - overlay overlay rw,lowerdir=/a,upperdir=/b\n",
    "22 1 0:21 /  rw - proc proc rw\n",
    "bad line without separator\n",
];

const TOKENS: &[&str] = &[
    " ", " - ", "\\040", "\\011", "\\012", "\\134", "\\999", "\\77", "0:21", "/", "/mnt/x",
    "shared:1", "ext4", "\n", "\r\n", "\0",
];

fn mutate_mountinfo(rng: &mut SplitMix64, base: &str) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !bytes.is_empty() => {
                let idx = rng.gen_range(bytes.len());
                bytes[idx] = rng.next_byte();
            }
            1 => {
                let idx = rng.gen_range(bytes.len() + 1);
                let tok = TOKENS[rng.gen_range(TOKENS.len())].as_bytes();
                bytes.splice(idx..idx, tok.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(12)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                for _ in 0..rng.gen_range(16) {
                    bytes.push(rng.next_byte());
                }
            }
        }
        if bytes.len() > 4096 {
            bytes.truncate(4096);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn fuzz_linux_mountinfo_no_panic() {
    let mut rng = SplitMix64::new(0x4d4f_554e_545f_3031);
    for _ in 0..2_500 {
        let base = MOUNTINFO_SEEDS[rng.gen_range(MOUNTINFO_SEEDS.len())];
        let src = mutate_mountinfo(&mut rng, base);

        let _ = unescape_mountinfo_field(&src);
        if let Ok(entries) = parse_mountinfo(&src) {
            assert!(entries.len() <= MAX_MOUNT_ENTRIES);
            for entry in &entries {
                assert!(!entry.mount_point.is_empty());
            }
            let _ = find_mount_in(&entries, Path::new("/var/my dir\ttab\\slash/sub"));
            let _ = find_mount_in(&entries, Path::new("/"));
        }
    }
}
