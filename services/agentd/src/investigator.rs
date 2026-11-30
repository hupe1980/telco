use std::sync::Arc;

use agentplane::model::{Completion, ModelCall, ModelError, ModelId, ModelProvider, Request};
use agentplane::prelude::*;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

pub const SKILL: &str = "billing.investigate";

/// The journal and provider receive only a vocabulary controlled by the service.
pub fn observations(changes: &[Value]) -> Vec<Value> {
    changes
        .iter()
        .map(|change| {
            let kind = change["kind"]
                .as_str()
                .filter(|k| {
                    matches!(
                        *k,
                        "recurring" | "discount" | "one-off" | "usage" | "included"
                    )
                })
                .unwrap_or("other");
            let decreases = change["delta"].as_str().is_some_and(|v| v.starts_with('-'));
            json!({
                "kind": kind,
                "direction": if decreases { "decrease" } else { "increase" },
                "removed": change["new_lines"].as_array().is_some_and(Vec::is_empty),
                "witness": change["final_discount"] == true
            })
        })
        .collect()
}

pub fn checked(index: usize, claim: &Value, rows: &[Value]) -> Option<Value> {
    let row = rows.get(index)?;
    match claim.as_str()? {
        "last_discount_month"
            if row["kind"] == "discount" && row["removed"] == true && row["witness"] == true => {}
        "change_only" => {}
        _ => return None,
    }
    Some(json!({"index":index,"claim":claim}))
}

#[derive(Debug)]
pub struct Investigator {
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

impl Investigator {
    async fn ask(
        &self,
        cx: &mut StepCtx<'_>,
        prompt: &Tainted<Value>,
        model: &ModelId,
        field: &str,
        choices: Value,
    ) -> Result<Tainted<Value>, SkillError> {
        let schema = json!({"type":"object","additionalProperties":false,"required":[field],"properties":{(field):choices}});
        let answer = cx
            .sink_with(prompt, |value| {
                ModelCall::new(self.provider.clone(), model.clone(), value)
                    .expecting(schema)
                    .with_max_output_tokens(1024)
            })
            .await?;
        Ok(answer.map(|completion| completion.structured.unwrap_or(Value::Null)))
    }
}

#[async_trait::async_trait]
impl Skill for Investigator {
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
        let rows = input.peek()["rows"].as_array().cloned().unwrap_or_default();
        let prompt = input.clone().map(|_| {
            let candidates: Vec<_> = rows.iter().map(|row| json!({
                "kind": row["kind"], "direction": row["direction"], "removed": row["removed"]
            })).collect();
            json!({"instruction":"Choose the zero-based index of the most informative change to inspect. Prefer a disappearing discount. Return JSON only. /no_think","changes":candidates})
        });
        let choice = self
            .ask(
                cx,
                &prompt,
                &model,
                "index",
                json!({"type":"integer","minimum":0,"maximum":rows.len().saturating_sub(1)}),
            )
            .await?;
        let Some(index) = choice.peek()["index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < rows.len())
        else {
            return Ok(Outcome::done(choice.map(|_| Value::Null)));
        };
        let prompt = input.map(|_|json!({"instruction":"Report last_discount_month only for a removed discount with a true final-month witness. Otherwise report change_only or handoff. Return JSON only. /no_think","observation":rows[index]}));
        let claim = self
            .ask(
                cx,
                &prompt,
                &model,
                "claim",
                json!({"type":"string","enum":["last_discount_month","change_only","handoff"]}),
            )
            .await?;
        Ok(Outcome::done(claim.map(|v| {
            checked(index, &v["claim"], &rows).unwrap_or(Value::Null)
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_categories_leave_billing_and_claims_need_evidence() {
        let rows = observations(&[
            json!({"kind":"customer@example.org","label":"Private","delta":"-47.11","new_lines":[],"final_discount":true}),
        ]);
        assert_eq!(
            rows[0],
            json!({"kind":"other","direction":"decrease","removed":true,"witness":true})
        );
        assert!(checked(0, &json!("last_discount_month"), &rows).is_none());
        assert!(checked(1, &json!("change_only"), &rows).is_none());
        assert!(checked(0, &json!("free text"), &rows).is_none());
    }
}
