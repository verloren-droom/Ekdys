//! Keep a small ordered page while scanning an authenticated snapshot in storage order.
pub(super) struct FirstPage<K, V, const SIZE: usize> {
    rows: Vec<(K, V)>,
}

impl<K: Ord, V, const SIZE: usize> FirstPage<K, V, SIZE> {
    pub(super) fn new() -> Self {
        Self {
            rows: Vec::with_capacity(SIZE + 1),
        }
    }

    // The extra match proves there is another page. Only then can a caller
    // skip a more expensive filter for keys beyond the current window.
    pub(super) fn has_more(&self) -> bool {
        self.rows.len() > SIZE
    }

    pub(super) fn past_window(&self, key: &K) -> bool {
        self.has_more() && *key > self.rows[SIZE].0
    }

    pub(super) fn insert(&mut self, key: K, value: V) {
        if self.past_window(&key) {
            return;
        }
        if self.has_more() {
            self.rows.pop();
        }
        let index = self.rows.partition_point(|(current, _)| *current < key);
        self.rows.insert(index, (key, value));
    }

    pub(super) fn rows(self) -> impl Iterator<Item = (K, V)> {
        self.rows.into_iter().take(SIZE)
    }
}
