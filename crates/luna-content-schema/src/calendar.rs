//! Shared validation for the first-party calendar data package (ADR-188).

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{sha256_hex, PackVersion};

pub const DOMAIN: &str = "lunarca.calendar.release.v1";
pub const APP_ID: &str = "calendar";
pub const SCHEMA: u32 = 1;
pub const MAX_RELEASE_BYTES: usize = 64 * 1024;
pub const MAX_PACKAGE_BYTES: usize = 16 * 1024;
const MAX_PRESETS: usize = 16;
const MAX_REVOCATIONS: usize = 128;

/// Official publisher trust anchor provisioned in the build independently of directory keys.
/// Unprovisioned builds can use the offline baseline.
pub fn official_publisher_key() -> Option<VerifyingKey> {
    let encoded = option_env!("LUNARCA_CALENDAR_PUBLISHER_PUBKEY")?;
    if !is_digest(encoded) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&encoded[index * 2..index * 2 + 2], 16).ok()?;
    }
    VerifyingKey::from_bytes(&bytes)
        .ok()
        .filter(|key| !key.is_weak())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SignedCalendarRelease {
    pub payload: String,
    pub signature: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarRelease {
    pub purpose: String,
    pub app_id: String,
    pub sequence: u64,
    pub revoked: Vec<CalendarRevocation>,
    pub package: Option<CalendarPackage>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarRevocation {
    Version(PackVersion),
    Sha256(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarPackage {
    pub version: PackVersion,
    pub schema: u32,
    pub host_min: PackVersion,
    pub host_max_exclusive: PackVersion,
    pub bytes: usize,
    pub sha256: String,
    pub data: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarData {
    pub display: Vec<DisplayMapping>,
    pub presets: Vec<MeetingPreset>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingCategory {
    Appointment,
    Meeting,
    Interview,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayMapping {
    pub category: MeetingCategory,
    pub label: MeetingCategory,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetId {
    Recording,
    Captions,
    Meeting,
    BilingualMeeting,
    BilingualInterview,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    AudioOnly,
    AfterMeeting,
    LiveAndSave,
    CaptionsOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Organize {
    Off,
    Prompt,
    MeetingMinutes,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeetingPreset {
    pub id: PresetId,
    pub recording: RecordingMode,
    pub translation: bool,
    pub organize: Organize,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum CalendarPackageError {
    #[error("calendar release exceeds its limits")]
    Limit,
    #[error("invalid calendar publisher signature")]
    Signature,
    #[error("invalid calendar release")]
    Release,
    #[error("calendar package does not match the declared bytes")]
    Digest,
    #[error("calendar package requires a compatible host")]
    IncompatibleHost,
    #[error("invalid calendar package data")]
    Data,
    #[error("calendar publisher sequence is older than the trusted sequence")]
    Rollback,
    #[error("calendar publisher reused a sequence or package version")]
    VersionConflict,
    #[error("calendar package has been revoked")]
    Revoked,
}

impl SignedCalendarRelease {
    /// # Errors
    /// Rejects oversized data, an invalid signature, or a malformed release envelope.
    pub fn verify(
        &self,
        publisher: &VerifyingKey,
    ) -> Result<CalendarRelease, CalendarPackageError> {
        use CalendarPackageError as Error;
        if self.payload.len() > MAX_RELEASE_BYTES {
            return Err(Error::Limit);
        }
        let signature = Signature::from_slice(&self.signature).map_err(|_| Error::Signature)?;
        publisher
            .verify_strict(self.payload.as_bytes(), &signature)
            .map_err(|_| Error::Signature)?;
        let release: CalendarRelease =
            serde_json::from_str(&self.payload).map_err(|_| Error::Release)?;
        if release.purpose != DOMAIN
            || release.app_id != APP_ID
            || release.sequence == 0
            || release.revoked.len() > MAX_REVOCATIONS
            || release.revoked.iter().collect::<BTreeSet<_>>().len() != release.revoked.len()
            || release.revoked.iter().any(
                |entry| matches!(entry, CalendarRevocation::Sha256(value) if !is_digest(value)),
            )
        {
            return Err(Error::Release);
        }
        Ok(release)
    }

    /// Validate a publication before putting it inside a service-signed catalog.
    ///
    /// # Errors
    /// Rejects an invalid signature, malformed data, or a candidate revoked in the same release.
    pub fn validate_for_publication(
        &self,
        publisher: &VerifyingKey,
    ) -> Result<CalendarRelease, CalendarPackageError> {
        let mut state = CalendarPublisherState::default();
        let release = state.apply(self, publisher)?;
        if let Some(package) = &release.package {
            state.remember_package(package)?;
        }
        Ok(release)
    }
}

impl CalendarPackage {
    /// Validate the package before offering it to a particular host.
    ///
    /// # Errors
    /// Rejects unsupported schemas, corrupt data, and unsupported preset combinations.
    pub fn validate(&self) -> Result<CalendarData, CalendarPackageError> {
        use CalendarPackageError as Error;
        if self.data.len() > MAX_PACKAGE_BYTES {
            return Err(Error::Limit);
        }
        if self.data.len() != self.bytes || sha256_hex(self.data.as_bytes()) != self.sha256 {
            return Err(Error::Digest);
        }
        if self.host_min >= self.host_max_exclusive {
            return Err(Error::Data);
        }
        if self.schema != SCHEMA {
            return Err(Error::IncompatibleHost);
        }
        let data: CalendarData = serde_json::from_str(&self.data).map_err(|_| Error::Data)?;
        if data.display.len() > 3 || data.presets.len() > MAX_PRESETS {
            return Err(Error::Limit);
        }
        let mut categories = BTreeSet::new();
        let mut presets = BTreeSet::new();
        if data
            .display
            .iter()
            .any(|item| !categories.insert(item.category))
            || data.presets.iter().any(|item| {
                !presets.insert(item.id)
                    || (item.recording == RecordingMode::AudioOnly && item.translation)
                    || (matches!(
                        item.recording,
                        RecordingMode::AudioOnly | RecordingMode::CaptionsOnly
                    ) && item.organize != Organize::Off)
            })
        {
            return Err(Error::Data);
        }
        Ok(data)
    }

    /// # Errors
    /// Rejects invalid data or a package outside the host version interval.
    pub fn validate_for_host(
        &self,
        host: PackVersion,
    ) -> Result<CalendarData, CalendarPackageError> {
        let data = self.validate()?;
        if !self.supports_host(host) {
            return Err(CalendarPackageError::IncompatibleHost);
        }
        Ok(data)
    }

    pub fn supports_host(&self, host: PackVersion) -> bool {
        (self.host_min..self.host_max_exclusive).contains(&host)
    }
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Publisher state is scoped to the application and survives server changes and uninstall.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarPublisherState {
    sequence: u64,
    release_digest: String,
    revoked: BTreeSet<CalendarRevocation>,
    package_digests: BTreeMap<PackVersion, String>,
}

impl CalendarPublisherState {
    /// Verify and apply a complete signed revocation snapshot before considering the candidate.
    /// Persist this state before activating a package or allowing an automatic meeting.
    ///
    /// # Errors
    /// Rejects invalid signatures, rollback, and conflicting publisher sequences.
    pub fn apply(
        &mut self,
        signed: &SignedCalendarRelease,
        publisher: &VerifyingKey,
    ) -> Result<CalendarRelease, CalendarPackageError> {
        use CalendarPackageError as Error;
        let release = signed.verify(publisher)?;
        let digest = sha256_hex(signed.payload.as_bytes());
        if release.sequence < self.sequence {
            return Err(Error::Rollback);
        }
        if release.sequence == self.sequence && self.release_digest != digest {
            return Err(Error::VersionConflict);
        }
        self.sequence = release.sequence;
        self.release_digest = digest;
        self.revoked = release.revoked.iter().cloned().collect();
        Ok(release)
    }

    pub fn is_revoked(&self, version: PackVersion, digest: &str) -> bool {
        self.revoked.contains(&CalendarRevocation::Version(version))
            || self
                .revoked
                .contains(&CalendarRevocation::Sha256(digest.to_owned()))
    }

    /// Record a validated identity before making the candidate available for installation.
    ///
    /// # Errors
    /// Rejects a version which the publisher has used for different bytes.
    pub fn remember_package(
        &mut self,
        package: &CalendarPackage,
    ) -> Result<CalendarData, CalendarPackageError> {
        let data = package.validate()?;
        if self.is_revoked(package.version, &package.sha256) {
            return Err(CalendarPackageError::Revoked);
        }
        if let Some(digest) = self.package_digests.get(&package.version) {
            if digest != &package.sha256 {
                return Err(CalendarPackageError::VersionConflict);
            }
        } else {
            self.package_digests
                .insert(package.version, package.sha256.clone());
        }
        Ok(data)
    }
}

/// Local data for the built-in app, available without a catalog or credentials.
pub fn bundled_package() -> CalendarPackage {
    let data = include_str!("calendar-baseline.json");
    CalendarPackage {
        version: PackVersion {
            major: 1,
            minor: 0,
            patch: 0,
        },
        schema: SCHEMA,
        host_min: PackVersion {
            major: 1,
            minor: 3,
            patch: 0,
        },
        host_max_exclusive: PackVersion {
            major: 2,
            minor: 0,
            patch: 0,
        },
        bytes: data.len(),
        sha256: sha256_hex(data.as_bytes()),
        data: data.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sign(
        sequence: u64,
        revoked: Vec<CalendarRevocation>,
        key: &SigningKey,
    ) -> SignedCalendarRelease {
        let payload = serde_json::to_string(&CalendarRelease {
            purpose: DOMAIN.to_owned(),
            app_id: APP_ID.to_owned(),
            sequence,
            revoked,
            package: None,
        })
        .unwrap();
        SignedCalendarRelease {
            signature: key.sign(payload.as_bytes()).to_bytes().to_vec(),
            payload,
        }
    }

    fn with_data(package: &CalendarPackage, data: String) -> CalendarPackage {
        CalendarPackage {
            bytes: data.len(),
            sha256: sha256_hex(data.as_bytes()),
            data,
            ..package.clone()
        }
    }

    #[test]
    fn offline_baseline_has_existing_modes_and_can_gain_a_selectable_preset() {
        let base = bundled_package();
        let mut data = base.validate_for_host(base.host_min).unwrap();
        assert_eq!(data.presets.len(), 2);
        data.presets.push(MeetingPreset {
            id: PresetId::BilingualMeeting,
            recording: RecordingMode::LiveAndSave,
            translation: true,
            organize: Organize::MeetingMinutes,
        });
        let update = with_data(&base, serde_json::to_string(&data).unwrap());
        assert_eq!(
            update
                .validate_for_host(base.host_min)
                .unwrap()
                .presets
                .len(),
            3
        );
        assert_eq!(
            update
                .validate_for_host(base.host_max_exclusive)
                .unwrap_err(),
            CalendarPackageError::IncompatibleHost
        );
    }

    #[test]
    fn rejects_corrupt_bytes_and_undeclared_capabilities() {
        let mut package = bundled_package();
        package.data.push(' ');
        assert_eq!(
            package.validate().unwrap_err(),
            CalendarPackageError::Digest
        );
        for data in [
            r#"{"display":[],"presets":[],"auto_record":true}"#,
            r#"{"display":[],"display":[],"presets":[]}"#,
            r#"{"display":[],"presets":[{"id":"recording","recording":"audio_only","translation":true,"organize":"off"}]}"#,
            r#"{"display":[{"category":"meeting","label":"https://example.test"}],"presets":[]}"#,
        ] {
            assert_eq!(
                with_data(&package, data.to_owned()).validate().unwrap_err(),
                CalendarPackageError::Data
            );
        }
        assert_eq!(
            with_data(&package, " ".repeat(MAX_PACKAGE_BYTES + 1))
                .validate()
                .unwrap_err(),
            CalendarPackageError::Limit
        );
    }

    #[test]
    fn publisher_revocation_survives_reload_and_cannot_be_cleared_by_replay() {
        let official = SigningKey::from_bytes(&[1; 32]);
        let organization = SigningKey::from_bytes(&[2; 32]);
        let pubkey = official.verifying_key();
        let package = bundled_package();
        let mut state = CalendarPublisherState::default();
        let before = sign(1, Vec::new(), &official);
        let ban = sign(
            2,
            vec![CalendarRevocation::Sha256(package.sha256.clone())],
            &official,
        );
        state.apply(&before, &pubkey).unwrap();
        state.apply(&ban, &pubkey).unwrap();
        let json = serde_json::to_vec(&state).unwrap();
        let mut state: CalendarPublisherState = serde_json::from_slice(&json).unwrap();
        assert!(state.is_revoked(package.version, &package.sha256));
        assert_eq!(
            state.remember_package(&package).unwrap_err(),
            CalendarPackageError::Revoked
        );
        assert_eq!(
            state.apply(&before, &pubkey).unwrap_err(),
            CalendarPackageError::Rollback
        );
        assert_eq!(
            state
                .apply(&sign(2, Vec::new(), &official), &pubkey)
                .unwrap_err(),
            CalendarPackageError::VersionConflict
        );
        assert_eq!(
            state
                .apply(&sign(3, Vec::new(), &organization), &pubkey)
                .unwrap_err(),
            CalendarPackageError::Signature
        );
        assert!(state.is_revoked(package.version, &package.sha256));
        state
            .apply(&sign(3, Vec::new(), &official), &pubkey)
            .unwrap();
        assert!(!state.is_revoked(package.version, &package.sha256));
    }

    #[test]
    fn verified_package_version_cannot_be_reused_for_other_bytes() {
        let base = bundled_package();
        let mut state = CalendarPublisherState::default();
        state.remember_package(&base).unwrap();
        let changed = with_data(&base, r#"{"display":[],"presets":[]}"#.to_owned());
        assert_eq!(
            state.remember_package(&changed).unwrap_err(),
            CalendarPackageError::VersionConflict
        );
    }

    #[test]
    fn publication_rejects_a_package_revoked_in_its_own_release() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let package = bundled_package();
        let mut publication = sign(1, vec![CalendarRevocation::Version(package.version)], &key);
        let mut content = publication.verify(&key.verifying_key()).unwrap();
        content.package = Some(package);
        publication.payload = serde_json::to_string(&content).unwrap();
        publication.signature = key.sign(publication.payload.as_bytes()).to_bytes().to_vec();
        assert_eq!(
            publication
                .validate_for_publication(&key.verifying_key())
                .unwrap_err(),
            CalendarPackageError::Revoked
        );
    }
}
