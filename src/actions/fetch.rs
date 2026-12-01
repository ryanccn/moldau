// SPDX-FileCopyrightText: 2025 Ryan Cao <hello@ryanccn.dev>
//
// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
};
use tokio::fs;

use eyre::Result;
use log::{debug, info};
use owo_colors::colors::Blue;

use archive_trait::{Archive as _, extract::ExtractPolicy};
use async_compression::tokio::bufread::GzipDecoder;
use tar_codec::TarArchive;
use zip_codec::ZipArchive;

use crate::{
    dirs,
    models::{PackageJsonBinOnly, Release, Resolution, Spec},
    util::{self, LogDisplay as _},
};

async fn unpack(release: &Release, bytes: &[u8], dest: &Path) -> Result<()> {
    match release {
        Release::Npm(_) => {
            TarArchive::new(GzipDecoder::new(bytes))
                .extract_in(dest, ExtractPolicy::default())
                .await?;
        }
        Release::Github(_) => {
            ZipArchive::open(Cursor::new(bytes))
                .await?
                .extract_in(dest, ExtractPolicy::default())
                .await?;
        }
    }

    Ok(())
}

pub async fn fetch_version(
    spec: &Spec,
    resolution: &Resolution,
) -> Result<(PathBuf, HashMap<String, String>)> {
    let release = &resolution.release;

    let cache_versions_dir = dirs::versions(spec.name);
    fs::create_dir_all(&cache_versions_dir).await?;

    let cache_dir = cache_versions_dir.join(release.version());

    if fs::metadata(&cache_dir).await.is_ok() {
        info!(
            "{} is already cached, not fetching",
            release.log_display::<Blue>()
        );
    } else {
        let unpack_dir = tempfile::Builder::new()
            .prefix(dirs::TEMP_PREFIX)
            .tempdir_in(dirs::cache())?;

        // Unpacking into a subdirectory keeps the temporary directory itself from becoming
        // the root that is moved into the cache.
        let unpack_target = unpack_dir.path().join("root");

        let bytes = util::download(&release.to_string(), release.url()).await?;
        release.verify(&bytes)?;

        unpack(release, &bytes, &unpack_target).await?;
        let unpack_root = util::find_root(&unpack_target).await?;

        spec.verify_integrity(&bytes, &unpack_root, resolution)
            .await?;

        match fs::rename(unpack_root, &cache_dir).await {
            Ok(()) => {}

            // Another process may have cached the same version in the meantime, in which case
            // its entry is just as good as the one we unpacked.
            Err(_) if fs::metadata(&cache_dir).await.is_ok() => {
                debug!("{release} was cached concurrently, discarding the copy we fetched");
            }

            Err(err) => return Err(err.into()),
        }

        unpack_dir.close()?;
    }

    let bin = PackageJsonBinOnly::read(&cache_dir).await?;
    Ok((cache_dir, bin))
}

pub async fn fetch_spec(spec: &Spec) -> Result<(PathBuf, HashMap<String, String>)> {
    let resolution = spec.resolve().await?;
    fetch_version(spec, &resolution).await
}
