//! 跨窗口变更通知：各领域维护递增修订号，窗口轮询比较后按需刷新。
//! 不依赖 UI 框架，可在任意线程触发。

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Config,
    Accounts,
    Instances,
    Folders,
    Java,
    Theme,
    Language,
    Game,
}

macro_rules! rev {
    ($name:ident) => {
        static $name: AtomicU64 = AtomicU64::new(1);
    };
}
rev!(CONFIG_REV);
rev!(ACCOUNTS_REV);
rev!(INSTANCES_REV);
rev!(FOLDERS_REV);
rev!(JAVA_REV);
rev!(THEME_REV);
rev!(LANGUAGE_REV);
rev!(GAME_REV);

fn slot(domain: Domain) -> &'static AtomicU64 {
    match domain {
        Domain::Config => &CONFIG_REV,
        Domain::Accounts => &ACCOUNTS_REV,
        Domain::Instances => &INSTANCES_REV,
        Domain::Folders => &FOLDERS_REV,
        Domain::Java => &JAVA_REV,
        Domain::Theme => &THEME_REV,
        Domain::Language => &LANGUAGE_REV,
        Domain::Game => &GAME_REV,
    }
}

pub fn bump(domain: Domain) {
    slot(domain).fetch_add(1, Ordering::Relaxed);
}

pub fn revision(domain: Domain) -> u64 {
    slot(domain).load(Ordering::Relaxed)
}
