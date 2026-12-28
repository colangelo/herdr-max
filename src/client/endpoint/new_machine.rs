//! What `herdr machine add` and the add-machine form share: the default name, the
//! checks, and the write to the catalog.

use std::io;

use super::{EndpointCatalog, ProfileId, SavedSshEndpoint, SshMachineMetadata, SshMetadataCache};

/// A machine that is not saved yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewMachine {
    pub(crate) target: String,
    pub(crate) label: String,
    pub(crate) session: String,
}

#[derive(Debug)]
pub(crate) enum SaveError {
    /// The catalog does not take it.
    Refused(String),
    Failed(io::Error),
}

/// The host of an SSH target, without the user, the port and the brackets of an
/// IPv6 address.
pub(crate) fn target_host(target: &str) -> &str {
    let url = target
        .strip_prefix("ssh://")
        .map(|authority| authority.trim_end_matches('/'));
    let authority = url.unwrap_or(target);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    match (url, host.strip_prefix('[')) {
        (Some(_), Some(bracketed)) => bracketed.split_once(']').map_or(host, |(ip, _)| ip),
        (Some(_), None) => host.split_once(':').map_or(host, |(host, _)| host),
        (None, _) => host,
    }
}

/// Names the machine after the SSH host, plus the session when it is not the default.
pub(crate) fn default_label(target: &str, session: &str) -> String {
    let host = target_host(target);
    if session == crate::session::DEFAULT_SESSION_NAME {
        host.to_owned()
    } else {
        format!("{host}/{session}")
    }
}

impl NewMachine {
    /// Whether the catalog takes it. Nothing is written.
    pub(crate) fn fits(&self, catalog: &EndpointCatalog) -> Result<(), String> {
        self.add_to(&mut catalog.clone()).map(|_| ())
    }

    /// Why it cannot be saved next to `saved`.
    pub(crate) fn taken(&self, saved: &[SavedSshEndpoint]) -> Result<(), String> {
        let taken = self.same_target(saved).or_else(|| self.same_label(saved));
        taken.map_or(Ok(()), Err)
    }

    /// What says that this address and session are saved.
    pub(crate) fn same_target(&self, saved: &[SavedSshEndpoint]) -> Option<String> {
        let profile = saved
            .iter()
            .find(|profile| profile.target == self.target && profile.session == self.session)?;
        let off = if profile.enabled { "" } else { ", disabled" };
        Some(format!(
            "{} is saved already as {}{off}",
            self.target, profile.label
        ))
    }

    /// What says that another machine has this name.
    pub(crate) fn same_label(&self, saved: &[SavedSshEndpoint]) -> Option<String> {
        let same = saved.iter().any(|profile| profile.label == self.label);
        same.then(|| format!("a machine named {} exists already", self.label))
    }

    fn add_to(&self, catalog: &mut EndpointCatalog) -> Result<ProfileId, String> {
        catalog.add_ssh(&self.label, &self.target, &self.session)
    }

    /// Saves it. The catalog is read again for that: setup can take long, and what
    /// was saved meanwhile stays. `accept` looks at it first.
    pub(crate) fn save(
        &self,
        metadata: Option<SshMachineMetadata>,
        accept: impl FnOnce(&EndpointCatalog) -> Result<(), String>,
    ) -> Result<ProfileId, SaveError> {
        let not_saved = |error: String| {
            SaveError::Failed(io::Error::other(format!(
                "remote prepared, but machine was not saved: {error}"
            )))
        };
        let mut catalog = EndpointCatalog::load().map_err(not_saved)?;
        accept(&catalog).map_err(SaveError::Refused)?;
        let id = self.add_to(&mut catalog).map_err(SaveError::Refused)?;
        catalog.store_profiles().map_err(not_saved)?;
        if let Some(metadata) = metadata {
            SshMetadataCache::new(id.as_str(), &self.target, &self.session)
                .map_err(SaveError::Failed)?
                .store(&metadata);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(target: &str, label: &str, session: &str) -> NewMachine {
        NewMachine {
            target: target.into(),
            label: label.into(),
            session: session.into(),
        }
    }

    #[test]
    fn the_same_target_or_name_is_taken() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Studio", "dev@studio", "default").unwrap();
        let taken = |catalog: &EndpointCatalog, target, label, session| {
            machine(target, label, session).taken(&catalog.ssh).err()
        };
        assert_eq!(
            taken(&catalog, "dev@studio", "other", "default").as_deref(),
            Some("dev@studio is saved already as Studio")
        );
        assert_eq!(
            taken(&catalog, "laptop", "Studio", "default").as_deref(),
            Some("a machine named Studio exists already")
        );
        // Another session of the same computer is another machine.
        assert_eq!(taken(&catalog, "dev@studio", "agents", "agents"), None);
        catalog.set_enabled(&id, false);
        let text = taken(&catalog, "dev@studio", "other", "default").unwrap();
        assert!(text.ends_with("as Studio, disabled"), "{text}");
    }

    #[test]
    fn a_machine_that_does_not_fit_leaves_the_catalog_alone() {
        let catalog = EndpointCatalog::default();
        assert!(machine("studio", "studio", "default")
            .fits(&catalog)
            .is_ok());
        assert!(machine("-oProxyCommand=x", "studio", "default")
            .fits(&catalog)
            .is_err());
        assert!(machine("studio", " ", "default").fits(&catalog).is_err());
        assert!(catalog.ssh.is_empty());
    }
}
