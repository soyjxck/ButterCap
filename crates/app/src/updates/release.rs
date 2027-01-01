//! Only stable releases from the ButterCap project are eligible for install.
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptDestroyKey, BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
};

// CNG ECDSA P-256 public blob for ButterCap.Release.v1. The private key is
// held separately by the release maintainer in Windows CNG.
const PUBLIC_KEY: [u8; 72] = [
    0x45, 0x43, 0x53, 0x31, 0x20, 0x00, 0x00, 0x00, 0x90, 0xd6, 0xd8, 0x7f, 0x29, 0x2b, 0x5e, 0x95,
    0x24, 0x9d, 0xec, 0xd3, 0x01, 0xcf, 0xe9, 0x3d, 0xed, 0xf2, 0xf9, 0x35, 0x9a, 0xe0, 0x4f, 0x8e,
    0x15, 0xdf, 0xa0, 0xed, 0xae, 0x3b, 0x8e, 0xe2, 0xa4, 0xbb, 0xde, 0xdf, 0x5c, 0x85, 0x4c, 0xc2,
    0xe9, 0x28, 0x30, 0xf9, 0x8b, 0xfc, 0x8d, 0x98, 0x39, 0x04, 0xc2, 0x6a, 0xc8, 0x03, 0x88, 0x51,
    0x89, 0xec, 0x70, 0x39, 0x1e, 0x9e, 0xfe, 0x90,
];

// Pin the repository ID as well as the asset's owner/name. A project rename
// requires a deliberate update to the expected release path.
const LATEST: &str = "https://api.github.com/repositories/1518717191/releases/latest";
const DOWNLOADS: &str = "https://github.com/soyjxck/buttercap/releases/download";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
    state: String,
}

pub(super) struct Update {
    pub version: Version,
    asset: Asset,
    signature_url: String,
}

fn fetch(url: &str, limit: u64, redirects: u32) -> Result<Vec<u8>> {
    #[cfg(feature = "update-verification")]
    let fixture = std::env::var_os("BUTTERCAP_UPDATE_VERIFICATION").is_some();
    #[cfg(not(feature = "update-verification"))]
    let fixture = false;
    let client = ureq::Agent::config_builder()
        .user_agent(concat!("ButterCap/", env!("CARGO_PKG_VERSION")))
        .https_only(!fixture)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(redirects)
        .timeout_global(Some(Duration::from_secs(if redirects == 0 {
            12
        } else {
            90
        })))
        .build()
        .new_agent();
    let mut response = client
        .get(url)
        .call()
        .context("Couldn’t reach GitHub Releases.")?;
    ensure!(response.status() == 200, "Unexpected response from GitHub.");
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

pub(super) fn check() -> Result<Option<Update>> {
    #[cfg(feature = "update-verification")]
    let (latest, downloads) = if std::env::var_os("BUTTERCAP_UPDATE_VERIFICATION").is_some() {
        (
            "http://127.0.0.1:45931/latest",
            "http://127.0.0.1:45931/download",
        )
    } else {
        (LATEST, DOWNLOADS)
    };
    #[cfg(not(feature = "update-verification"))]
    let (latest, downloads) = (LATEST, DOWNLOADS);
    let release: Release = serde_json::from_slice(&fetch(latest, 1024 * 1024, 0)?)?;
    select_update(release, downloads)
}

fn select_update(release: Release, downloads: &str) -> Result<Option<Update>> {
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .context("Invalid version tag.")?,
    )?;
    ensure!(
        !release.draft && !release.prerelease && version.pre.is_empty() && version.build.is_empty(),
        "Expected a stable release."
    );
    if version <= Version::parse(VERSION)? {
        return Ok(None);
    }
    let name = format!("ButterCap-{version}-win-x64.zip");
    let signature_name = format!("{name}.sig");
    let mut archives = release.assets.iter().filter(|a| a.name == name);
    let asset = archives
        .next()
        .context("The Windows download isn’t available yet.")?;
    ensure!(archives.next().is_none(), "Duplicate Windows update.");
    let mut signatures = release.assets.iter().filter(|a| a.name == signature_name);
    let signature = signatures
        .next()
        .context("The update has no project signature.")?;
    ensure!(signatures.next().is_none(), "Duplicate project signature.");
    let signature_url = format!("{downloads}/v{version}/{signature_name}");
    ensure!(
        signature.state == "uploaded"
            && signature.size == 64
            && signature.browser_download_url == signature_url,
        "Invalid project signature metadata."
    );
    ensure!(
        asset.state == "uploaded"
            && asset.browser_download_url == format!("{downloads}/v{version}/{name}")
            && (1..=64 * 1024 * 1024).contains(&asset.size)
            && asset
                .digest
                .as_deref()
                .is_some_and(|d| d.starts_with("sha256:") && d.len() == 71),
        "Invalid Windows release metadata."
    );
    Ok(Some(Update {
        version,
        asset: Asset {
            name: asset.name.clone(),
            browser_download_url: asset.browser_download_url.clone(),
            size: asset.size,
            digest: asset.digest.clone(),
            state: asset.state.clone(),
        },
        signature_url,
    }))
}

impl Update {
    pub fn download(self) -> Result<Vec<u8>> {
        let bytes = fetch(&self.asset.browser_download_url, self.asset.size + 1, 4)?;
        let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
        ensure!(
            bytes.len() as u64 == self.asset.size && self.asset.digest.as_deref() == Some(&digest),
            "The download failed its SHA-256 check."
        );
        let signature = fetch(&self.signature_url, 65, 4)?;
        verify_signature(&bytes, &signature)?;
        Ok(bytes)
    }
}

fn verify_signature(bytes: &[u8], signature: &[u8]) -> Result<()> {
    ensure!(signature.len() == 64, "Invalid project signature length.");
    let hash = Sha256::digest(bytes);
    let mut algorithm = std::ptr::null_mut();
    let mut key = std::ptr::null_mut();
    // SAFETY: CNG receives fixed-size buffers and owned handles are closed
    // after verification, including on import or signature failure.
    let valid = unsafe {
        let opened = BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_ECDSA_P256_ALGORITHM,
            std::ptr::null(),
            0,
        );
        if opened < 0 {
            false
        } else {
            let imported = BCryptImportKeyPair(
                algorithm,
                std::ptr::null_mut(),
                BCRYPT_ECCPUBLIC_BLOB,
                &mut key,
                PUBLIC_KEY.as_ptr(),
                PUBLIC_KEY.len() as u32,
                0,
            );
            let verified = imported >= 0
                && BCryptVerifySignature(
                    key,
                    std::ptr::null(),
                    hash.as_ptr(),
                    hash.len() as u32,
                    signature.as_ptr(),
                    signature.len() as u32,
                    0,
                ) >= 0;
            if !key.is_null() {
                BCryptDestroyKey(key);
            }
            BCryptCloseAlgorithmProvider(algorithm, 0);
            verified
        }
    };
    ensure!(valid, "The ButterCap project signature is invalid.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DOWNLOADS, Release, select_update, verify_signature};

    #[test]
    fn accepts_lowercase_github_downloads_only_from_the_pinned_project() {
        let release = || -> Release {
            let base = "https://github.com/soyjxck/buttercap/releases/download/v99.0.0";
            let name = "ButterCap-99.0.0-win-x64.zip";
            serde_json::from_value(serde_json::json!({
                "tag_name": "v99.0.0", "draft": false, "prerelease": false,
                "assets": [
                    {
                        "name": name, "browser_download_url": format!("{base}/{name}"),
                        "state": "uploaded", "size": 4096, "digest": format!("sha256:{}", "a".repeat(64))
                    },
                    {
                        "name": format!("{name}.sig"), "browser_download_url": format!("{base}/{name}.sig"),
                        "state": "uploaded", "size": 64
                    }
                ]
            }))
            .unwrap()
        };
        assert!(select_update(release(), DOWNLOADS).unwrap().is_some());
        for index in 0..2 {
            let mut other = release();
            let url = &mut other.assets[index].browser_download_url;
            *url = url.replace("/soyjxck/", "/other/");
            assert!(select_update(other, DOWNLOADS).is_err());
        }
    }

    // Signed once with the release key. This is not an installable ZIP.
    const MESSAGE: &[u8] = b"ButterCap signature validation fixture";
    const SIGNATURE: [u8; 64] = [
        0x87, 0xce, 0x7e, 0x0b, 0x12, 0x6c, 0x30, 0xc7, 0x19, 0x3a, 0x7c, 0x73, 0x1e, 0xa5, 0xcc,
        0xb6, 0x7b, 0xb4, 0xee, 0x7f, 0xa9, 0x7b, 0xcc, 0x99, 0x81, 0x54, 0x6d, 0xe5, 0xcb, 0x3d,
        0x63, 0x02, 0x52, 0xfa, 0x93, 0x2c, 0x3a, 0xaa, 0xe9, 0xab, 0x2d, 0x37, 0x7d, 0xe4, 0x4c,
        0x15, 0x99, 0xc5, 0xc9, 0x5a, 0x0d, 0xbc, 0x84, 0xd1, 0x91, 0x8b, 0x10, 0xaa, 0xd4, 0xcd,
        0x7a, 0xf0, 0x53, 0xc1,
    ];

    #[test]
    fn verifies_project_signature_and_rejects_tampering() {
        assert!(verify_signature(MESSAGE, &SIGNATURE).is_ok());
        assert!(verify_signature(b"Changed payload", &SIGNATURE).is_err());
        let mut altered = SIGNATURE;
        altered[0] ^= 1;
        assert!(verify_signature(MESSAGE, &altered).is_err());
        assert!(verify_signature(MESSAGE, &SIGNATURE[..63]).is_err());
    }
}
