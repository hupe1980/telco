WITH evidence AS (
  SELECT d.*,s.contract_id,s.active_from,s.ends_on,
    CASE WHEN $2::uuid IS NULL THEN d.reported_at ELSE p.observed_at END AS start_at,
    CASE WHEN $3::uuid IS NULL THEN d.repaired_at ELSE f.observed_at END AS end_at
  FROM outage_details d JOIN subscriptions s ON s.id=d.subscription
  LEFT JOIN outage_observations p ON p.id=$2 AND p.case_id=d.id AND p.status='reported'
  LEFT JOIN outage_observations f ON f.id=$3 AND f.case_id=d.id AND f.status='fixed'
  WHERE d.id=$1
), dates AS (
  SELECT e.*,(start_at AT TIME ZONE 'Europe/Berlin')::date AS report,
       (end_at AT TIME ZONE 'Europe/Berlin')::date AS repair
  FROM evidence e
), checks AS (
SELECT report,repair,COALESCE((end_at AT TIME ZONE 'Europe/Berlin')::time='00:00',false) AS midnight,
       COALESCE(c.consumer AND c.start_on<=report AND active_from<=report AND (ends_on IS NULL OR ends_on>=COALESCE(repair,report)) AND (c.ended_on IS NULL OR c.ended_on>=COALESCE(repair,report)),false) AS eligible_contract,
       (evidence_conflict AND $2 IS NULL) OR COALESCE(end_at<start_at,false) AS conflict,
       EXISTS(SELECT FROM outage_details x WHERE x.subscription=d.subscription AND x.id<>d.id
           AND COALESCE(x.reported_at,x.reported_on::timestamp AT TIME ZONE 'Europe/Berlin') < COALESCE(d.latest_repair,'infinity')
           AND COALESCE(d.reported_at,d.reported_on::timestamp AT TIME ZONE 'Europe/Berlin') < COALESCE(x.latest_repair,'infinity')) AS overlap,
       EXISTS(SELECT FROM service_status_facts sf WHERE sf.subscription=d.subscription AND sf.kind='outage'
              AND (sf.data->>'incident'=d.id::text OR (
                  (sf.data->>'reported_on')::date <= COALESCE(repair,'infinity')
                  AND (sf.data->>'status'='reported' OR sf.effective_on>=report)))
              AND (sf.data->>'approved_cents' IS NOT NULL OR sf.data->>'booked_cents' IS NOT NULL OR sf.data->>'reference' IS NOT NULL)) OR d.external_resolution IS NOT NULL AS historical_payment,
       EXISTS(SELECT FROM plan_assignments pa WHERE pa.subscription_id=d.subscription
              AND lower(pa.valid)>report AND lower(pa.valid)<COALESCE(repair,$4::date)) AS tariff_changed
FROM dates d JOIN contracts c ON c.id=d.contract_id
 ) SELECT report,repair,midnight,conflict,
        CASE WHEN overlap THEN 'overlap' WHEN historical_payment THEN 'prior'
             WHEN NOT eligible_contract OR tariff_changed THEN 'contract' END AS exception
   FROM checks
