# Trogdor

A standalone account monitor and automatic account router for AI command-line tools.

The implementation uses Rust, Iced/wgpu, Tokio, and SQLite. Account monitoring and routing run independently of the desktop window.

Development is starting with isolated profiles, configurable quota policies, a background service, managed CLI launches, and a GPU-rendered desktop monitor. Provider capabilities and verification limits will be documented as they are implemented.
