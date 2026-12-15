//! Device-local calendar package activation (ADR-188).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use luna_content_schema::calendar::{
    bundled_package, CalendarData, CalendarPackage, CalendarPackageError, CalendarPublisherState,
    SignedCalendarRelease,
};
use luna_content_schema::PackVersion;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const STATE_FILE: &str = "calendar-packages.json";
const MAX_STATE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Error)]
pub enum PackageStoreError {
    #[error(transparent)]
    InvalidPackage(#[from] CalendarPackageError),
    #[error("calendar package state could not be read or persisted")]
    State,
    #[error("the requested calendar package is no longer available")]
    CandidateChanged,
    #[error("the requested calendar package is not newer")]
    AlreadyInstalled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageIdentity {
    pub version: PackVersion,
    pub sha256: String,
}

impl From<&CalendarPackage> for PackageIdentity {
    fn from(package: &CalendarPackage) -> Self {
        Self {
            version: package.version,
            sha256: package.sha256.clone(),
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    publisher: CalendarPublisherState,
    installed: Option<SignedCalendarRelease>,
}

/// The app owns one store per device profile. Calls are serialized with app lifecycle changes.
/// Catalog callbacks observe a signed release. Only the app's explicit install path activates it.
pub struct CalendarPackages {
    path: PathBuf,
    publisher: Option<VerifyingKey>,
    host: PackVersion,
    state: State,
    healthy: bool,
}

impl CalendarPackages {
    /// Missing state denotes a fresh profile. Unreadable or damaged state fails closed.
    ///
    /// # Errors
    /// Cannot read state or register the built-in package identity.
    pub fn open(
        profile: &Path,
        publisher: VerifyingKey,
        host: PackVersion,
    ) -> Result<Self, PackageStoreError> {
        Self::open_with_publisher(profile, Some(publisher), host)
    }

    /// # Errors
    /// Cannot read state or register the built-in package identity.
    pub fn open_with_publisher(
        profile: &Path,
        publisher: Option<VerifyingKey>,
        host: PackVersion,
    ) -> Result<Self, PackageStoreError> {
        let path = profile.join(STATE_FILE);
        let mut state = read_state(&path)?;
        match state.publisher.remember_package(&bundled_package()) {
            Ok(_) | Err(CalendarPackageError::Revoked) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Self {
            path,
            publisher,
            host,
            state,
            healthy: true,
        })
    }

    /// Persist a trusted publication, even when the candidate is absent or incompatible.
    ///
    /// # Errors
    /// Publisher verification, rollback, or storage failure.
    pub fn observe(
        &mut self,
        signed: &SignedCalendarRelease,
    ) -> Result<Option<PackageIdentity>, PackageStoreError> {
        let mut state = self.state.clone();
        let publisher = self
            .publisher
            .as_ref()
            .ok_or(CalendarPackageError::Signature)?;
        let release = state.publisher.apply(signed, publisher)?;
        let candidate = release
            .package
            .map(|package| {
                state.publisher.remember_package(&package)?;
                if !package.supports_host(self.host) {
                    return Err(CalendarPackageError::IncompatibleHost);
                }
                Ok(PackageIdentity::from(&package))
            })
            .transpose();
        if !self.healthy || state.publisher != self.state.publisher {
            self.persist(state)?;
        }
        candidate.map_err(PackageStoreError::from)
    }

    /// Resolve the installed package or offline baseline. The app separately checks app enablement.
    ///
    /// # Errors
    /// Missing trustworthy state, an invalid installed package, or a revoked effective package.
    pub fn current(&self) -> Result<(PackageIdentity, CalendarData), PackageStoreError> {
        if !self.healthy {
            return Err(PackageStoreError::State);
        }
        let package = self.installed_package()?;
        self.read_package(&package)
    }

    /// Revalidate the currently offered signed catalog entry against the confirmation and
    /// persist the replacement in one atomic write.
    ///
    /// # Errors
    /// Invalid, revoked, removed, stale, or non-increasing candidate, or storage failure.
    pub fn install(
        &mut self,
        offered: &SignedCalendarRelease,
        confirmed: &PackageIdentity,
    ) -> Result<(), PackageStoreError> {
        if self.observe(offered)?.as_ref() != Some(confirmed) {
            return Err(PackageStoreError::CandidateChanged);
        }
        if self
            .installed_package()
            .is_ok_and(|installed| confirmed.version <= installed.version)
        {
            return Err(PackageStoreError::AlreadyInstalled);
        }
        let mut state = self.state.clone();
        state.installed = Some(offered.clone());
        self.persist(state)
    }

    /// Remove the downloaded package and preserve profile-level publisher decisions.
    ///
    /// # Errors
    /// Storage failure.
    pub fn uninstall(&mut self) -> Result<(), PackageStoreError> {
        let mut state = self.state.clone();
        state.installed = None;
        self.persist(state)
    }

    /// Restore bundled data after confirming repair. Publisher decisions stay in force.
    ///
    /// # Errors
    /// The baseline is not eligible or storage is unavailable.
    pub fn repair_baseline(&mut self) -> Result<(), PackageStoreError> {
        self.read_package(&bundled_package())?;
        self.uninstall()
    }

    fn installed_package(&self) -> Result<CalendarPackage, PackageStoreError> {
        match &self.state.installed {
            Some(signed) => signed
                .verify(
                    self.publisher
                        .as_ref()
                        .ok_or(CalendarPackageError::Signature)?,
                )?
                .package
                .ok_or(PackageStoreError::State),
            None => Ok(bundled_package()),
        }
    }

    fn read_package(
        &self,
        package: &CalendarPackage,
    ) -> Result<(PackageIdentity, CalendarData), PackageStoreError> {
        if self
            .state
            .publisher
            .is_revoked(package.version, &package.sha256)
        {
            return Err(CalendarPackageError::Revoked.into());
        }
        Ok((
            PackageIdentity::from(package),
            package.validate_for_host(self.host)?,
        ))
    }

    fn persist(&mut self, state: State) -> Result<(), PackageStoreError> {
        if write_state(&self.path, &state).is_err() {
            self.state.publisher = state.publisher;
            self.healthy = false;
            return Err(PackageStoreError::State);
        }
        self.state = state;
        self.healthy = true;
        Ok(())
    }
}

fn read_state(path: &Path) -> Result<State, PackageStoreError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        Err(_) => return Err(PackageStoreError::State),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PackageStoreError::State)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(PackageStoreError::State);
    }
    serde_json::from_slice(&bytes).map_err(|_| PackageStoreError::State)
}

fn write_state(path: &Path, state: &State) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let bytes = serde_json::to_vec(state)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(&bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use luna_content_schema::calendar::{CalendarRelease, CalendarRevocation, APP_ID, DOMAIN};
    use luna_content_schema::sha256_hex;

    fn release(
        key: &SigningKey,
        sequence: u64,
        package: Option<CalendarPackage>,
        revoked: Vec<CalendarRevocation>,
    ) -> SignedCalendarRelease {
        let payload = serde_json::to_string(&CalendarRelease {
            purpose: DOMAIN.to_owned(),
            app_id: APP_ID.to_owned(),
            sequence,
            package,
            revoked,
        })
        .unwrap();
        SignedCalendarRelease {
            signature: key.sign(payload.as_bytes()).to_bytes().to_vec(),
            payload,
        }
    }

    #[test]
    fn a_new_preset_requires_activation_and_keeps_its_identity_on_restart() {
        let root = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[3; 32]);
        let mut package = bundled_package();
        let host = package.host_min;
        let mut store = CalendarPackages::open(root.path(), key.verifying_key(), host).unwrap();
        let (baseline, data) = store.current().unwrap();
        assert_eq!(data.presets.len(), 2);
        package.version.minor += 1;
        package.data = r#"{"display":[],"presets":[{"id":"bilingual_meeting","recording":"live_and_save","translation":true,"organize":"meeting_minutes"}]}"#.to_owned();
        package.bytes = package.data.len();
        package.sha256 = sha256_hex(package.data.as_bytes());
        let catalog = release(&key, 1, Some(package), vec![]);
        let candidate = store.observe(&catalog).unwrap().unwrap();
        assert_eq!(store.current().unwrap().0, baseline);
        assert!(matches!(
            store.install(&catalog, &baseline),
            Err(PackageStoreError::CandidateChanged)
        ));
        store.install(&catalog, &candidate).unwrap();
        let store = CalendarPackages::open(root.path(), key.verifying_key(), host).unwrap();
        let (active, data) = store.current().unwrap();
        assert_eq!(active, candidate);
        assert!(data.presets[0].translation);
    }

    #[test]
    fn revocation_only_update_blocks_offline_baseline_after_uninstall() {
        let root = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[4; 32]);
        let base = bundled_package();
        let mut store =
            CalendarPackages::open(root.path(), key.verifying_key(), base.host_min).unwrap();
        let ban = release(
            &key,
            2,
            None,
            vec![CalendarRevocation::Version(base.version)],
        );
        assert!(store.observe(&ban).unwrap().is_none());
        store.uninstall().unwrap();
        let mut store =
            CalendarPackages::open(root.path(), key.verifying_key(), base.host_min).unwrap();
        let stale = release(&key, 1, None, vec![]);
        assert!(matches!(
            store.observe(&stale),
            Err(PackageStoreError::InvalidPackage(
                CalendarPackageError::Rollback
            ))
        ));
        assert!(matches!(
            store.current(),
            Err(PackageStoreError::InvalidPackage(
                CalendarPackageError::Revoked
            ))
        ));
    }

    #[test]
    fn unreadable_publisher_state_cannot_silently_restore_the_baseline() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(STATE_FILE), b"{").unwrap();
        let key = SigningKey::from_bytes(&[5; 32]);
        assert!(matches!(
            CalendarPackages::open(root.path(), key.verifying_key(), bundled_package().host_min),
            Err(PackageStoreError::State)
        ));
    }

    #[test]
    fn incompatible_candidate_does_not_prevent_a_revocation() {
        let root = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[6; 32]);
        let base = bundled_package();
        let mut store =
            CalendarPackages::open(root.path(), key.verifying_key(), base.host_min).unwrap();
        let mut next = base.clone();
        next.version.major += 1;
        next.host_min.major += 1;
        next.host_max_exclusive.major += 1;
        let catalog = release(
            &key,
            1,
            Some(next),
            vec![CalendarRevocation::Version(base.version)],
        );
        assert!(matches!(
            store.observe(&catalog),
            Err(PackageStoreError::InvalidPackage(
                CalendarPackageError::IncompatibleHost
            ))
        ));
        let store =
            CalendarPackages::open(root.path(), key.verifying_key(), base.host_min).unwrap();
        assert!(matches!(
            store.current(),
            Err(PackageStoreError::InvalidPackage(
                CalendarPackageError::Revoked
            ))
        ));
    }
}
