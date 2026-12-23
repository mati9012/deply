use std::iter::once;

use crate::{DomainName, InvalidValue, ServiceName, Slug};

const MAX_LABEL: usize = 63;
const MAX_SERVER_DOMAIN: usize = 253 - MAX_LABEL - 1;
const RESERVED_LABEL: &str = "deply";
const CHECKED_LABEL: &str = "deply-check";
const URL_VARIABLE: &str = "DEPLY_URL";

#[derive(Clone, Debug, PartialEq, Eq, sqlx::Type)]
#[sqlx(transparent)]
pub struct ServerDomain(DomainName);

impl ServerDomain {
    #[must_use]
    pub fn hostname(&self) -> &DomainName {
        &self.0
    }

    #[must_use]
    pub fn checked_hostname(&self) -> Option<DomainName> {
        self.with_label(CHECKED_LABEL)
    }

    #[must_use]
    pub fn panel_hostname(&self) -> Option<DomainName> {
        self.with_label(RESERVED_LABEL)
    }

    #[must_use]
    pub fn contains(&self, hostname: &DomainName) -> bool {
        hostname
            .as_str()
            .split_once('.')
            .is_some_and(|(_, parent)| parent == self.0.as_str())
    }

    pub fn candidates(
        &self,
        service: Option<&ServiceName>,
        application: &Slug,
        project: &Slug,
    ) -> impl Iterator<Item = DomainName> {
        let service = service.map(|service| to_label(service.as_str()));
        let service = service.as_deref().filter(|service| !service.is_empty());
        let short = service
            .into_iter()
            .chain([application.as_str()])
            .collect::<Vec<_>>()
            .join("-");
        let long = format!("{short}-{project}");
        once(shortened(&short, ""))
            .filter(|label| label != RESERVED_LABEL && label != CHECKED_LABEL)
            .chain(once(shortened(&long, "")))
            .chain((2..=u16::MAX).map(move |number| shortened(&long, &format!("-{number}"))))
            .filter_map(|label| self.with_label(&label))
    }

    fn with_label(&self, label: &str) -> Option<DomainName> {
        DomainName::try_from(format!("{label}.{}", self.0)).ok()
    }
}

impl TryFrom<DomainName> for ServerDomain {
    type Error = InvalidValue;

    fn try_from(hostname: DomainName) -> Result<Self, Self::Error> {
        if hostname.as_str().len() > MAX_SERVER_DOMAIN {
            return Err(InvalidValue::new("Use a shorter domain."));
        }
        Ok(Self(hostname))
    }
}

#[must_use]
pub fn url_variable(service: Option<&ServiceName>) -> String {
    service.map_or_else(
        || URL_VARIABLE.to_owned(),
        |service| {
            let name = service.as_str().to_uppercase().replace(['-', '.'], "_");
            format!("{URL_VARIABLE}_{name}")
        },
    )
}

fn to_label(value: &str) -> String {
    value
        .to_lowercase()
        .replace(['_', '.'], "-")
        .trim_matches('-')
        .to_owned()
}

fn shortened(label: &str, suffix: &str) -> String {
    let kept: String = label.chars().take(MAX_LABEL - suffix.len()).collect();
    format!("{}{suffix}", kept.trim_end_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(
        service: Option<&str>,
        application: &str,
        project: &str,
    ) -> Result<Vec<String>, InvalidValue> {
        let hostname = DomainName::try_from("firma.pl".to_owned())?;
        let service = service
            .map(|name| ServiceName::try_from(name.to_owned()))
            .transpose()?;
        Ok(ServerDomain::try_from(hostname)?
            .candidates(
                service.as_ref(),
                &Slug::try_from(application.to_owned())?,
                &Slug::try_from(project.to_owned())?,
            )
            .take(3)
            .map(|hostname| hostname.to_string())
            .collect())
    }

    #[test]
    fn addresses_are_short_and_fall_back_to_the_project() -> Result<(), InvalidValue> {
        assert_eq!(
            candidates(None, "web", "shop")?,
            ["web.firma.pl", "web-shop.firma.pl", "web-shop-2.firma.pl"]
        );
        assert_eq!(
            candidates(Some("My_Api.v1"), "web", "shop")?[0],
            "my-api-v1-web.firma.pl"
        );
        assert_eq!(candidates(None, "deply", "shop")?[0], "deply-shop.firma.pl");
        Ok(())
    }

    #[test]
    fn long_names_stay_valid_and_distinct() -> Result<(), InvalidValue> {
        let name = "a".repeat(40);
        let found = candidates(Some(&"s".repeat(63)), &name, &name)?;
        assert_eq!(found.len(), 3);
        assert_ne!(found[1], found[2]);
        Ok(())
    }

    #[test]
    fn only_direct_subdomains_belong_to_the_server() -> Result<(), InvalidValue> {
        let domain = |name: &str| DomainName::try_from(name.to_owned());
        let server = ServerDomain::try_from(domain("firma.pl")?)?;
        assert!(server.contains(&domain("web.firma.pl")?));
        for other in ["firma.pl", "a.b.firma.pl", "web.xfirma.pl"] {
            assert!(!server.contains(&domain(other)?));
        }
        Ok(())
    }

    #[test]
    fn variables_are_named_after_services() -> Result<(), InvalidValue> {
        let service = ServiceName::try_from("my-api.v1".to_owned())?;
        assert_eq!(url_variable(None), "DEPLY_URL");
        assert_eq!(url_variable(Some(&service)), "DEPLY_URL_MY_API_V1");
        Ok(())
    }
}
