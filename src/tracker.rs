use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Counters {
    pub unique: u64,
    pub duplicates: u64,
    pub reordered: u64,
    pub invalid_sequence: u64,
}

pub struct Tracker {
    expected: u64,
    bits: Vec<u64>,
    highest: u64,
    pub counters: Counters,
    pub first_gap_sequence: Option<u64>,
}

impl Tracker {
    pub fn new(expected: u64) -> Self {
        Self {
            expected,
            bits: vec![0; expected.div_ceil(64) as usize],
            highest: 0,
            counters: Counters::default(),
            first_gap_sequence: None,
        }
    }

    pub fn observe(&mut self, seq: u64) {
        if seq == 0 || seq > self.expected {
            self.counters.invalid_sequence += 1;
            return;
        }
        let n = seq - 1;
        let word = &mut self.bits[(n / 64) as usize];
        let mask = 1u64 << (n % 64);
        if *word & mask != 0 {
            self.counters.duplicates += 1;
            return;
        }
        *word |= mask;
        self.counters.unique += 1;
        if seq > self.highest + 1 && self.first_gap_sequence.is_none() {
            self.first_gap_sequence = Some(self.highest + 1);
        }
        if seq < self.highest {
            self.counters.reordered += 1;
        }
        self.highest = self.highest.max(seq);
    }

    pub fn provisional_gaps(&self) -> u64 {
        self.highest - self.counters.unique
    }

    pub fn missing_ranges(&self) -> Vec<[u64; 2]> {
        let mut ranges = Vec::new();
        let mut start = None;
        for seq in 1..=self.expected {
            let n = seq - 1;
            let seen = self.bits[(n / 64) as usize] & (1u64 << (n % 64)) != 0;
            match (start, seen) {
                (None, false) => start = Some(seq),
                (Some(first), true) => {
                    ranges.push([first, seq - 1]);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(first) = start {
            ranges.push([first, self.expected]);
        }
        ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_first_last_and_total_loss() {
        let mut t = Tracker::new(5);
        assert_eq!(t.missing_ranges(), vec![[1, 5]]);
        for s in [2, 3, 4] {
            t.observe(s);
        }
        assert_eq!(t.missing_ranges(), vec![[1, 1], [5, 5]]);
    }
    #[test]
    fn detects_exactly_one_missing_packet_across_bitmap_boundaries() {
        for missing in [1, 64, 65, 130] {
            let mut t = Tracker::new(130);
            for seq in 1..=130 {
                if seq != missing {
                    t.observe(seq);
                }
            }
            assert_eq!(t.counters.unique, 129);
            assert_eq!(t.missing_ranges(), vec![[missing, missing]]);
        }
    }
    #[test]
    fn reorder_fills_gaps_duplicates_do_not_inflate_delivery() {
        let mut t = Tracker::new(65);
        for s in [1, 65, 0, 66, 65] {
            t.observe(s);
        }
        assert_eq!(t.provisional_gaps(), 63);
        for s in 2..65 {
            t.observe(s);
        }
        assert!(t.missing_ranges().is_empty());
        assert_eq!(t.first_gap_sequence, Some(2));
        assert_eq!(t.counters.unique, 65);
        assert_eq!(t.counters.duplicates, 1);
        assert_eq!(t.counters.reordered, 63);
        assert_eq!(t.counters.invalid_sequence, 2);
    }
}
