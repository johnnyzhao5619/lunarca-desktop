//! Desktop application lifecycle for the signed calendar package (ADR-188).

use std::path::Path;
use std::sync::{Arc, Mutex};

use luna_cloud::CatalogDelivery;
use luna_content::calendar::{CalendarPackages, PackageIdentity, PackageStoreError};
use luna_content_schema::calendar::{official_publisher_key, CalendarData, SignedCalendarRelease};
use luna_content_schema::PackVersion;
use tauri::Manager as _;

pub(crate) use luna_content_schema::calendar::APP_ID as CALENDAR_ID;

#[derive(Default)]
pub(crate) struct CalendarMarket {
    packages: Mutex<Option<CalendarPackages>>,
    pub(crate) lifecycle: Mutex<()>,
}

impl CalendarMarket {
    fn with_store<T>(
        &self,
        profile: &Path,
        run: impl FnOnce(&mut CalendarPackages) -> Result<T, PackageStoreError>,
    ) -> Result<T, PackageStoreError> {
        let mut slot = self.packages.lock().map_err(|_| PackageStoreError::State)?;
        if slot.is_none() {
            let host = PackVersion::parse(env!("CARGO_PKG_VERSION"))
                .map_err(|_| PackageStoreError::State)?;
            *slot = Some(CalendarPackages::open_with_publisher(
                profile,
                official_publisher_key(),
                host,
            )?);
        }
        run(slot.as_mut().ok_or(PackageStoreError::State)?)
    }

    pub(crate) fn observe(&self, profile: &Path, publication: &SignedCalendarRelease) -> bool {
        self.with_store(profile, |store| {
            let _ = store.observe(publication);
            store.current()
        })
        .is_ok()
    }
}

pub(crate) fn publication(
    delivery: Option<CatalogDelivery<serde_json::Value>>,
) -> Option<SignedCalendarRelease> {
    let mut delivery = delivery?;
    if delivery.variant.is_some() || delivery.entries.len() != 1 {
        return None;
    }
    serde_json::from_value(delivery.entries.pop()?).ok()
}

fn use_store<T>(
    app: &tauri::AppHandle,
    run: impl FnOnce(&mut CalendarPackages) -> Result<T, PackageStoreError>,
) -> Result<T, PackageStoreError> {
    let profile = app
        .path()
        .app_data_dir()
        .map_err(|_| PackageStoreError::State)?;
    let market = app
        .try_state::<Arc<CalendarMarket>>()
        .ok_or(PackageStoreError::State)?;
    let last = app
        .try_state::<luna_cloud::commands::Catalogs>()
        .and_then(|catalogs| catalogs.calendar.last_calendar_publication())
        .and_then(|last| serde_json::from_value(last).ok());
    if let Some(last) = last {
        market.observe(&profile, &last);
    }
    market.with_store(&profile, run)
}

fn offered(app: &tauri::AppHandle) -> Option<SignedCalendarRelease> {
    if !crate::cloud::evaluate_for(app).allowed() {
        return None;
    }
    let catalogs = app.try_state::<luna_cloud::commands::Catalogs>()?;
    publication(catalogs.calendar.current())
}

pub(crate) fn snapshot(
    app: &tauri::AppHandle,
) -> (Option<PackageIdentity>, Option<PackageIdentity>) {
    let offer = offered(app);
    use_store(app, |store| {
        let candidate = offer
            .as_ref()
            .and_then(|signed| store.observe(signed).ok().flatten());
        let active = store.current().ok().map(|(identity, _)| identity);
        let candidate = candidate.filter(|new| {
            active
                .as_ref()
                .is_none_or(|active| new.version > active.version)
        });
        Ok((active, candidate))
    })
    .unwrap_or_default()
}

pub(crate) fn active(
    app: &tauri::AppHandle,
) -> Result<(PackageIdentity, CalendarData), PackageStoreError> {
    use_store(app, |store| store.current())
}

pub(crate) fn check_candidate(app: &tauri::AppHandle) -> Result<(), PackageStoreError> {
    if let Some(signed) = offered(app) {
        use_store(app, |store| store.observe(&signed)).map(|_| ())
    } else {
        Ok(())
    }
}

pub(crate) fn update(app: &tauri::AppHandle) -> Result<(), PackageStoreError> {
    if !crate::cloud::evaluate_for(app).allowed() {
        return Err(PackageStoreError::CandidateChanged);
    }
    let catalogs = app
        .try_state::<luna_cloud::commands::Catalogs>()
        .ok_or(PackageStoreError::CandidateChanged)?;
    let profile = app
        .path()
        .app_data_dir()
        .map_err(|_| PackageStoreError::State)?;
    let market = app
        .try_state::<Arc<CalendarMarket>>()
        .ok_or(PackageStoreError::State)?;
    catalogs
        .calendar
        .with_calendar_offer(|offer| {
            if !crate::cloud::evaluate_for(app).allowed() {
                return Err(PackageStoreError::CandidateChanged);
            }
            let signed =
                serde_json::from_value(offer).map_err(|_| PackageStoreError::CandidateChanged)?;
            market.with_store(&profile, |store| {
                let candidate = store
                    .observe(&signed)?
                    .ok_or(PackageStoreError::CandidateChanged)?;
                store.install(&signed, &candidate)
            })
        })
        .ok_or(PackageStoreError::CandidateChanged)?
}

pub(crate) fn uninstall(app: &tauri::AppHandle) -> Result<(), PackageStoreError> {
    use_store(app, CalendarPackages::uninstall)
}

pub(crate) fn repair_baseline(app: &tauri::AppHandle) -> Result<(), PackageStoreError> {
    use_store(app, CalendarPackages::repair_baseline)
}
