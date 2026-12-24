//! What the user chose for single sites. It is stored like permissions.

use aegis_core::{Site, SiteSettings};
use rusqlite::params;

use crate::{StorageError, StorageService};

const GRANTED: &str = "granted";
const DENIED: &str = "denied";

/// The name of each choice, and where its value is.
type Choice = (&'static str, fn(&mut SiteSettings) -> &mut bool);
const CHOICES: [Choice; 3] = [
    ("javascript", |it| &mut it.scripts),
    ("cookies", |it| &mut it.cookies),
    ("block-trackers", |it| &mut it.blocks_trackers),
];

impl StorageService {
    /// What the user chose for a site, and what applies to all sites besides that.
    pub fn site_settings(&self, site: &Site) -> Result<SiteSettings, StorageError> {
        let mut settings = SiteSettings::default();
        let mut stmt = self.conn.prepare_cached(
            "SELECT permission, state FROM permissions WHERE top_level_site = ?1 AND origin = ?1",
        )?;
        let rows = stmt.query_map(params![site.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (name, state) = row?;
            if let Some((_, value)) = CHOICES.iter().find(|(it, _)| *it == name) {
                *value(&mut settings) = state == GRANTED;
            }
        }
        Ok(settings)
    }

    /// Keep what the user chose for a site. Nothing is stored if that is the same as
    /// for all sites.
    pub fn set_site_settings(
        &self,
        site: &Site,
        mut settings: SiteSettings,
    ) -> Result<(), StorageError> {
        let mut usual = SiteSettings::default();
        let transaction = self.conn.unchecked_transaction()?;
        for (name, value) in CHOICES {
            let is_on = *value(&mut settings);
            if is_on == *value(&mut usual) {
                transaction.execute(
                    "DELETE FROM permissions
                     WHERE top_level_site = ?1 AND origin = ?1 AND permission = ?2",
                    params![site.as_str(), name],
                )?;
            } else {
                transaction.execute(
                    "INSERT OR REPLACE INTO permissions(top_level_site, origin, permission, state)
                     VALUES (?1, ?1, ?2, ?3)",
                    params![site.as_str(), name, if is_on { GRANTED } else { DENIED }],
                )?;
            }
        }
        Ok(transaction.commit()?)
    }
}
