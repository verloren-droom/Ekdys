use super::*;
use management::LogFilter;
use std::ops::RangeInclusive;

// An exact event ID already identifies the only possible encrypted page.
pub(super) fn search_range(filter: &LogFilter, first: u64, last: u64) -> RangeInclusive<u64> {
    let Some(id) = filter.query.trim().strip_prefix('#') else {
        return first..=last;
    };
    let page = id
        .split_once('.')
        .and_then(|(page, _)| page.parse().ok())
        .unwrap_or(0);
    first.max(page)..=last.min(page)
}

pub(super) fn matcher(filter: &LogFilter) -> impl Fn(&Value) -> bool {
    let level = filter.level.map(|level| json!(level));
    let query = filter.query.trim().to_ascii_lowercase();
    move |row| {
        let time = row["at"].as_u64();
        level.as_ref().is_none_or(|level| row["level"] == *level)
            && filter
                .from
                .is_none_or(|from| time.is_some_and(|at| at >= from))
            && filter
                .until
                .is_none_or(|until| time.is_some_and(|at| at < until))
            && match query.strip_prefix('#') {
                Some(id) => row["id"] == id,
                None => {
                    query.is_empty()
                        || ["id", "action", "source", "code", "result"]
                            .iter()
                            .any(|key| {
                                row[*key]
                                    .as_str()
                                    .is_some_and(|value| value.contains(&query))
                            })
                }
            }
    }
}

impl Journal {
    pub(in super::super) fn cleanup(
        &mut self,
        filter: &LogFilter,
        review: Option<&str>,
        deadline: Instant,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Value {
        let live = || {
            if Instant::now() < deadline {
                Ok(())
            } else {
                Err("management_deadline")
            }
        };
        let matches = matcher(filter);
        let mut digest = self.context.clone();
        digest.update(b"\0Ekdys log cleanup\0\x01");
        let mut buffer = Zeroizing::new(serde_json::to_vec(filter).expect("log filter"));
        digest.update(&buffer);
        let mut count = 0_u64;
        let mut pages = Vec::new();
        for page in search_range(filter, self.first, self.last) {
            if live().is_err() {
                return json!({"state":"rejected","code":"management_deadline"});
            }
            let Ok((_, data)) = self.read(page) else {
                return json!({"state":"rejected","code":UNAVAILABLE});
            };
            let before = count;
            for row in data.entries.iter().filter(|row| matches(row)) {
                buffer.clear();
                serde_json::to_writer(&mut *buffer, row).expect("log event");
                digest.update(&buffer);
                count += 1;
            }
            if review.is_some() && (count > before || data.entries.is_empty()) {
                pages.push(page);
            }
        }
        let hash = encode_hex(digest.finish().as_ref());
        let Some(expected) = review else {
            return json!({"state":"log-cleanup-review","count":count,"review":hash});
        };
        if hash != expected || count == 0 {
            return json!({"state":"rejected","code":"management_log_changed"});
        }
        // This directory's exclusive lease covers the review check and every page commit.
        self.revision += 1;
        let mut removed = 0;
        for page in pages {
            let mut update = || -> Result<usize, &'static str> {
                live()?;
                let (file, mut data) = self.read(page)?;
                let before = data.entries.len();
                data.entries.retain(|row| !matches(row));
                // Only reclaim a contiguous prefix. Keep the last sequence even after a full clear.
                if data.entries.is_empty() && page == self.first && page < self.last {
                    let target = self.directory.page(page)?;
                    current()?;
                    live()?;
                    target.remove_verified(&file)?;
                    self.first += 1;
                    return Ok(before);
                }
                if before == data.entries.len() {
                    return Ok(0);
                }
                let mut bytes = Zeroizing::new(serde_json::to_vec(&data).map_err(|_| UNAVAILABLE)?);
                self.write(page, &mut bytes, &|| {
                    current()?;
                    live()
                })?;
                Ok(before - data.entries.len())
            };
            match update() {
                Ok(n) => removed += n,
                Err(_) => {
                    return json!({"state":"partial","code":"management_log_cleanup_unknown","removed":removed});
                }
            }
        }
        json!({"state":"logs-cleared","removed":removed})
    }
}
