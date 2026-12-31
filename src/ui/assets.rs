//! Application asset source: the bundled Lucide/GPUI Kit icon catalog plus the
//! Polaris brand SVGs and app icon that ship in `assets/polaris/`.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// Polaris brand assets, embedded from the repository.
const OWN_ASSETS: &[(&str, &[u8])] = &[
    ("polaris/logo.svg", include_bytes!("../../assets/polaris/logo.svg")),
    ("polaris/logo-light.svg", include_bytes!("../../assets/polaris/logo-light.svg")),
    ("polaris/icon.png", include_bytes!("../../assets/polaris/icon.png")),
];

/// The asset source registered with `gpui_kit::application().with_assets`.
#[derive(Clone, Copy, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = OWN_ASSETS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        // `AllAssets::load` returns an error for unknown paths; treat those as
        // absent so a missing icon renders blank instead of failing the frame.
        match <gpui_kit::assets::AllAssets as AssetSource>::load(&gpui_kit::assets::AllAssets, path) {
            Ok(found) => Ok(found),
            Err(_) => Ok(None),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = <gpui_kit::assets::AllAssets as AssetSource>::list(&gpui_kit::assets::AllAssets, path).unwrap_or_default();
        paths.extend(OWN_ASSETS.iter().map(|(name, _)| SharedString::from(*name)).filter(|name| name.starts_with(path)));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
