//! The drafting skill: one model call that words a confirmed briefing as a German reply.
//!
//! The model never sees an account, subscription, usage or bill id: only the line's label,
//! amount, dates and its claims' kinds, values and sentences ([`projection`]). Whatever it
//! returns is shown only after [`telco_core::explain::check_draft`] finds every number in
//! it in the briefing.

use std::sync::Arc;

use agentplane::model::{Completion, ModelCall, ModelError, ModelId, ModelProvider, Request};
use agentplane::prelude::*;
use serde_json::{Value, json};
use telco_core::explain::Briefing;
use tokio::sync::Semaphore;

pub const SKILL: &str = "billing.reply-draft";

/// The longest draft accepted, in characters.
pub const MAX_DRAFT: usize = 1200;

const INSTRUCTION: &str = "Schreibe eine kurze, freundliche Antwort an eine Kundin oder einen \
Kunden auf Deutsch, höchstens fünf Sätze, die erklärt, warum diese Rechnungsposition diesen \
Betrag hat. Verwende nur die Zahlen, Daten und Beträge aus den Fakten und nenne keine anderen. \
Versprich nichts, biete keine Gutschrift an und stelle keine Fragen. Gib nur JSON zurück. /no_think";

/// What the model may see of a briefing.
pub fn projection(b: &Briefing) -> Value {
    json!({
        "label": b.label,
        "amount": b.amount,
        "from": b.from,
        "to": b.to,
        "facts": b.claims.iter().map(|c| json!({
            "kind": c.kind,
            "values": c.values,
            "sentence": c.text,
        })).collect::<Vec<_>>(),
    })
}

#[derive(Debug)]
pub struct Drafter {
    pub provider: Arc<dyn ModelProvider>,
}

/// Limit live effects outside the replayable skill.
#[derive(Debug)]
pub struct LimitedProvider {
    pub provider: Arc<dyn ModelProvider>,
    pub slots: Semaphore,
}

#[async_trait::async_trait]
impl ModelProvider for LimitedProvider {
    fn gen_ai_provider(&self) -> Option<&str> {
        self.provider.gen_ai_provider()
    }
    fn request_profile(&self, model: &ModelId) -> Value {
        self.provider.request_profile(model)
    }

    async fn complete(&self, request: Request<'_>) -> Result<Completion, ModelError> {
        let _slot = self
            .slots
            .try_acquire()
            .map_err(|_| ModelError::Unreachable {
                model: request.model.clone(),
                detail: "Provider capacity reached".into(),
            })?;
        self.provider.complete(request).await
    }
}

#[async_trait::async_trait]
impl Skill for Drafter {
    fn descriptor(&self) -> SkillDescriptor {
        SkillDescriptor::new(SKILL).provides(SKILL)
    }

    async fn invoke(
        &self,
        cx: &mut StepCtx<'_>,
        input: Tainted<Value>,
    ) -> Result<Outcome, SkillError> {
        let Some(name) = input.peek()["model"].as_str() else {
            return Ok(Outcome::done(input.map(|_| Value::Null)));
        };
        let model = ModelId::new("chat-completions", name);
        let schema = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["text"],
            "properties": {"text": {"type": "string", "maxLength": MAX_DRAFT}},
        });
        let prompt = input.map(|v| json!({"instruction": INSTRUCTION, "facts": v["briefing"]}));
        let answer = cx
            .sink_with(&prompt, |value| {
                ModelCall::new(self.provider.clone(), model.clone(), value)
                    .expecting(schema)
                    .with_max_output_tokens(1024)
            })
            .await?;
        Ok(Outcome::done(answer.map(|c| {
            c.structured
                .and_then(|v| v["text"].as_str().map(str::to_owned))
                .map_or(Value::Null, |text| json!({"text": text}))
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use telco_core::explain::{Cite, Claim, ClaimKind, Verdict};

    #[test]
    fn the_model_sees_no_id() {
        let b = Briefing {
            line: 4,
            item: "calls-mobile".into(),
            kind: "usage".into(),
            label: "Anrufe in Mobilfunknetze".into(),
            amount: "2.85".into(),
            from: "2026-12-01".into(),
            to: "2026-12-31".into(),
            verdict: Verdict::Confirmed,
            claims: vec![Claim {
                kind: ClaimKind::Usage,
                values: [("records".to_owned(), "2".to_owned())].into(),
                cites: [
                    Cite::Usage {
                        records: vec!["usage-record-secret".into()],
                    },
                    Cite::Contract {
                        subscription: "subscription-secret".into(),
                        event: telco_core::explain::ContractEvent::Start,
                        date: "2026-10-01".into(),
                    },
                ]
                .into(),
                text: "2 Vorgänge.".into(),
            }],
        };
        let seen = projection(&b).to_string();
        assert!(!seen.contains("secret"), "{seen}");
        assert!(seen.contains("2 Vorgänge"));
    }
}
