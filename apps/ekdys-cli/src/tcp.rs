//! Shared TCP implementation; application tests retain the same journeys.
#[cfg(test)]
pub(crate) use ekdys_peer::tcp::connect;
#[cfg(test)]
pub(crate) mod tests;
