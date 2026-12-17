//! Forneth 核心层：与 UI 框架无关的配置、Java、任务与后续的下载/账户逻辑。

pub mod accounts;
pub mod config;
pub mod diagnosis;
pub mod download;
pub mod events;
pub mod instance_ops;
pub mod instances;
pub mod http;
pub mod java;
pub mod launch;
pub mod logger;
pub mod minecraft;
pub mod modpack;
pub mod platform;
pub mod providers;
pub mod secret_store;
pub mod services;
pub mod skin;
pub mod tasks;
pub mod updater;
pub mod version;
