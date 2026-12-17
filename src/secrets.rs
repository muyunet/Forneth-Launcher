//! 应用级私密常量：在编译期嵌入二进制，不写入 TOML，不写日志，不暴露给界面。
//!
//! 本地构建时用环境变量注入真实值（不会进入 Git 仓库）：
//!   FORNETH_MS_CLIENT_ID、FORNETH_MS_TENANT、FORNETH_CURSEFORGE_API_KEY
//! 未提供时使用空占位值。

pub const MS_OAUTH_CLIENT_ID: &str = match option_env!("FORNETH_MS_CLIENT_ID") {
    Some(v) => v,
    None => "",
};

pub const MS_OAUTH_TENANT: &str = match option_env!("FORNETH_MS_TENANT") {
    Some(v) => v,
    None => "consumers",
};


pub const USER_AGENT: &str = concat!("Forneth/", env!("CARGO_PKG_VERSION"));
