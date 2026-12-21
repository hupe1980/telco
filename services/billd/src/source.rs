//! The source billd reads contract facts from: contractd, or anything standing where it
//! stands. `GET` on fixed paths, the id a parsed UUID, with billd's own token —
//! an event's subject never becomes a URL.

use serde::de::DeserializeOwned;
use uuid::Uuid;

/// The four kinds of resource billd reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `customer/{id}` → `GET /customers/{id}`.
    Customer,
    /// `billing-account/{id}` → `GET /billing-accounts/{id}`.
    BillingAccount,
    /// `contract/{id}` → `GET /contracts/{id}`.
    Contract,
    /// `subscription/{id}` → `GET /subscriptions/{id}`.
    Subscription,
}

/// An event subject billd acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    /// What it is.
    pub kind: Kind,
    /// Which one.
    pub id: Uuid,
}

impl Subject {
    /// `customer|billing-account|contract|subscription` + `/` + a UUID; nothing else.
    pub fn parse(s: &str) -> Option<Self> {
        let (kind, id) = s.split_once('/')?;
        let kind = match kind {
            "customer" => Kind::Customer,
            "billing-account" => Kind::BillingAccount,
            "contract" => Kind::Contract,
            "subscription" => Kind::Subscription,
            _ => return None,
        };
        // A hyphenated UUID only: no path, no query, no encoding tricks.
        if id.len() != 36 {
            return None;
        }
        Uuid::try_parse(id).ok().map(|id| Self { kind, id })
    }

    /// A subject of `kind` and `id`.
    pub fn new(kind: Kind, id: Uuid) -> Self {
        Self { kind, id }
    }

    /// The fixed read path.
    pub fn path(&self) -> String {
        let collection = match self.kind {
            Kind::Customer => "customers",
            Kind::BillingAccount => "billing-accounts",
            Kind::Contract => "contracts",
            Kind::Subscription => "subscriptions",
        };
        format!("/{collection}/{}", self.id.hyphenated())
    }
}

/// The source cannot answer now; the delivery is answered 503 and retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable(pub String);

/// contractd's REST reads, over HTTP.
#[derive(Clone)]
pub struct Source {
    base: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("base", &telco_service::config::redact_url(&self.base))
            .finish_non_exhaustive()
    }
}

impl Source {
    /// A source at `base` (`https://contractd.example`), read with `token`.
    pub fn new(base: &str, token: Option<String>) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            token,
            client: telco_service::delivery::client(),
        }
    }

    /// Reads `subject`'s current state: `Ok(None)` when the source answers 404.
    pub async fn read<T: DeserializeOwned>(
        &self,
        subject: &Subject,
    ) -> Result<Option<T>, Unavailable> {
        self.get(&subject.path()).await
    }

    /// Reads the immutable award approved for this case.
    pub(crate) async fn compensation_award(
        &self,
        collection: &'static str,
        case_id: Uuid,
    ) -> Result<Option<telco_service::compensation::CompensationAward>, Unavailable> {
        self.get(&format!("/{collection}/{case_id}/award")).await
    }

    /// Enters a reviewed plan change. The same command is entered once.
    pub(crate) async fn change_plan(
        &self,
        command: &telco_service::remedy::Switch,
    ) -> Result<serde_json::Value, crate::chargingd::Refused> {
        let mut request = self
            .client
            .post(format!("{}/agent-plan-changes", self.base))
            .timeout(std::time::Duration::from_secs(10))
            .json(command);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        crate::chargingd::checked(request)
            .await?
            .json()
            .await
            .map_err(|_| crate::chargingd::Refused {
                transient: true,
                conflict: false,
                message: "Ungültiger Beleg der Vertragsverwaltung.".into(),
            })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, Unavailable> {
        let mut req = self.client.get(format!("{}{path}", self.base));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let res = req.send().await.map_err(|e| {
            Unavailable(if e.is_timeout() { "timeout" } else { "connect" }.to_owned())
        })?;
        match res.status() {
            s if s == reqwest::StatusCode::NOT_FOUND => Ok(None),
            s if s.is_success() => res
                .json::<T>()
                .await
                .map(Some)
                .map_err(|_| Unavailable(format!("{path} answered a body billd cannot read"))),
            s => Err(Unavailable(format!("{path} answered {s}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_four_kinds_and_a_uuid_make_a_subject() {
        let id = "0193a4e2-7c1a-7000-8000-000000000001";
        let s = Subject::parse(&format!("contract/{id}")).unwrap();
        assert_eq!(s.path(), format!("/contracts/{id}"));
        assert_eq!(
            Subject::parse(&format!("billing-account/{id}"))
                .unwrap()
                .path(),
            format!("/billing-accounts/{id}")
        );
        for bad in [
            "subscription/../billing-accounts".to_owned(),
            format!("bill/{id}"),
            format!("contract/{id}/void"),
            format!("contract/{id}?x=1"),
            format!("contract//{id}"),
            "contract/0193a4e27c1a70008000000000000001".to_owned(),
            format!("Contract/{id}"),
            String::new(),
        ] {
            assert!(Subject::parse(&bad).is_none(), "{bad}");
        }
    }
}
