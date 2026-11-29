pub mod conversation;
pub mod discovery;
pub mod model;
pub mod profiles;
pub mod provider;
pub mod service;
pub mod store;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
