//! Linux host integrations. AT-SPI support requires the `linux-accessibility` feature.

#[cfg(feature = "linux-accessibility")]
pub mod accessibility;
