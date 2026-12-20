//! Sign-in and sessions, and the machinery every later module stands on.

pub mod client_ip;
pub mod origin;
pub mod rate_limit;

#[cfg(test)]
mod tests;
