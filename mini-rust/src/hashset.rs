//! 직접 구현한 문자열 해시 셋 (C 버전 hashset.c 를 옮긴 것).
//!
//!  - 해시 함수: FNV-1a (64비트)
//!  - 충돌 처리: 체이닝(같은 칸의 항목을 연결 리스트로 잇는다)
//!  - 자동 확장: 항목 수가 칸 수의 3/4 를 넘으면 칸을 두 배로 늘리고 다시 배치(재해싱)
//!
//! 각 항목에는 값을 하나 붙일 수 있어서 "키 → 값" 맵처럼도 쓸 수 있다.
//! 항목은 넣은 순서대로 `entries` 배열에 쌓이므로 출력 순서가 항상 같다.
//! C 버전의 포인터 연결 리스트 대신, 배열 위치(usize)로 다음 항목을 가리킨다(안전한 Rust).

const INITIAL_BUCKETS: usize = 16;

/// FNV-1a 64비트 해시: 바이트마다 `h ^= byte; h *= 1099511628211`
pub fn fnv1a(key: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub struct Entry<V> {
    pub key: String,
    pub value: V,
    hash: u64,
    /// 같은 칸의 다음 항목(체이닝)
    next: Option<usize>,
}

pub struct HashSet<V> {
    /// 칸마다 첫 항목의 위치
    buckets: Vec<Option<usize>>,
    /// 넣은 순서대로의 항목
    entries: Vec<Entry<V>>,
}

impl<V> Default for HashSet<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> HashSet<V> {
    pub fn new() -> Self {
        HashSet { buckets: vec![None; INITIAL_BUCKETS], entries: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    fn slot(&self, hash: u64) -> usize {
        (hash % self.buckets.len() as u64) as usize
    }

    /// key 가 있으면 그 항목의 위치
    pub fn find(&self, key: &str) -> Option<usize> {
        let hash = fnv1a(key);
        let mut cur = self.buckets[self.slot(hash)];
        while let Some(i) = cur {
            let e = &self.entries[i];
            if e.hash == hash && e.key == key {
                return Some(i);
            }
            cur = e.next;
        }
        None
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.find(key).map(|i| &self.entries[i].value)
    }

    /// key 를 넣는다. 이미 있으면 (기존 위치, false), 새로 넣었으면 (새 위치, true).
    /// 새로 넣을 때만 make_value 로 값을 만든다.
    pub fn insert_with(&mut self, key: &str, make_value: impl FnOnce() -> V) -> (usize, bool) {
        if let Some(i) = self.find(key) {
            return (i, false);
        }
        if (self.entries.len() + 1) * 4 > self.buckets.len() * 3 {
            self.rehash(self.buckets.len() * 2);
        }
        let hash = fnv1a(key);
        let slot = self.slot(hash);
        let idx = self.entries.len();
        self.entries.push(Entry { key: key.to_string(), value: make_value(), hash, next: self.buckets[slot] });
        self.buckets[slot] = Some(idx);
        (idx, true)
    }

    /// 칸 수를 바꾸고 모든 항목을 다시 배치한다.
    fn rehash(&mut self, nbuckets: usize) {
        self.buckets = vec![None; nbuckets];
        for i in 0..self.entries.len() {
            let slot = (self.entries[i].hash % nbuckets as u64) as usize;
            self.entries[i].next = self.buckets[slot];
            self.buckets[slot] = Some(i);
        }
    }

    pub fn entry(&self, idx: usize) -> &Entry<V> {
        &self.entries[idx]
    }

    pub fn value_mut(&mut self, idx: usize) -> &mut V {
        &mut self.entries[idx].value
    }

    /// 넣은 순서대로 돈다.
    pub fn iter(&self) -> impl Iterator<Item = &Entry<V>> {
        self.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_official_vectors() {
        assert_eq!(fnv1a(""), 0xcbf29ce484222325);
        assert_eq!(fnv1a("a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a("foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn insert_find_and_duplicates() {
        let mut s: HashSet<i32> = HashSet::new();
        let (a, created) = s.insert_with("src/app.py", || 1);
        assert!(created);
        let (b, created) = s.insert_with("src/app.py", || 2);
        assert!(!created);
        assert_eq!(a, b);
        assert_eq!(s.get("src/app.py"), Some(&1));
        assert_eq!(s.get("없음"), None);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn rehash_keeps_everything_and_order() {
        let mut s: HashSet<usize> = HashSet::new();
        for i in 0..20_000 {
            s.insert_with(&format!("file{i}.txt"), || i);
        }
        assert_eq!(s.len(), 20_000);
        assert!(s.bucket_count() * 3 >= s.len() * 4);
        for i in (0..20_000).step_by(997) {
            assert_eq!(s.get(&format!("file{i}.txt")), Some(&i));
        }
        let order: Vec<usize> = s.iter().map(|e| e.value).take(5).collect();
        assert_eq!(order, vec![0, 1, 2, 3, 4]);
    }
}
