SELECT jsonb_build_object(
  'id',s.id,'contract_id',c.id,'product',s.product,'state',s.state,'plan',p.plan,'book_version',p.book_version,
  'appointments',COALESCE((
    SELECT jsonb_agg(jsonb_build_object('id',a.id,
      'appointment_on',(SELECT e->'data'->'on' FROM jsonb_array_elements(a.evidence) WITH ORDINALITY r(e,n)
          WHERE e->>'kind'='agreed' ORDER BY n DESC LIMIT 1),
      'approved_cents',round(a.approved_amount*100)::bigint,
      'source','Terminservice','expected_on',CASE WHEN a.evidence->-1->>'kind'='agreed'
                          THEN a.evidence->-1->'data'->>'on' END,
      'next_step',CASE WHEN a.approved_on IS NOT NULL THEN 'Gutschrift im Rechnungskonto prüfen.'
                       WHEN a.evidence->-1->>'kind'='agreed' THEN 'Vereinbarten Termin wahrnehmen.'
                       WHEN a.evidence->-1->>'kind'='failed' THEN 'Terminservice prüft den ausgefallenen Besuch.'
                       WHEN a.evidence->-1->>'kind'='called-off' THEN 'Terminservice prüft den abgesagten Termin.' END,
      'status',CASE WHEN a.approved_on IS NOT NULL THEN 'approved'
                    WHEN a.decision IS NOT NULL THEN 'review'
                    WHEN a.evidence->-1->>'kind'='done' THEN 'done'
                    WHEN a.evidence->-1->>'kind'='failed' THEN 'failed'
                    WHEN a.evidence->-1->>'kind'='called-off' THEN 'called-off'
                    WHEN a.evidence->-1->>'kind'='agreed' THEN 'agreed'
                    ELSE 'registered' END
    ) ORDER BY a.registered_on DESC,a.id) FROM appointment_details a WHERE a.subscription=s.id AND a.account=$1
  ),'[]'::jsonb),
  'outages',COALESCE((SELECT jsonb_agg(jsonb_build_object('id',o.id,'reported_on',o.reported_on) ORDER BY o.reported_on DESC,o.id) FROM outage_details o WHERE o.subscription=s.id),'[]'::jsonb),
  'outage',CASE WHEN managed.id IS NULL THEN facts.latest->'outage' ELSE
     jsonb_build_object('kind','outage','managed',true,'incident',managed.id,'status',CASE WHEN managed.repaired_at IS NULL THEN 'reported' ELSE 'fixed' END,
       'reported_on',managed.reported_on,'date',COALESCE(managed.repaired_on,managed.reported_on),'updated_on',COALESCE(managed.repaired_on,managed.reported_on),
       'estimate_cents',CASE WHEN managed.reviewed_revision=managed.revision THEN COALESCE(managed.breakdown->'estimate_cents',managed.breakdown->'net_cents') END,
       'approved_cents',managed.approved_cents,'booked_cents',NULL,'reference',NULL,'source','Netzbetrieb','through',COALESCE((managed.frozen_review->'breakdown'->>'through')::date,(CASE WHEN managed.reviewed_revision=managed.revision THEN managed.breakdown->>'through' END)::date,managed.repaired_on-1),'rule','DE-TKG-58-3-outage') END,'switch',facts.latest->'switch','porting',facts.latest->'porting',
  'arrears',facts.latest->'arrears','timeline',COALESCE((
    SELECT jsonb_agg(jsonb_build_object('kind',kind,'status',data->>'status','date',effective_on,'source',data->>'source','next_step',data->>'next_step','expected_on',data->>'expected_on','incident',data->>'incident') ORDER BY effective_on DESC,seq DESC)
    FROM service_status_facts WHERE subscription=s.id AND kind NOT IN ('selective-block','notice') AND effective_on<=$2
  ),'[]'::jsonb),
  'selective_blocks',COALESCE((
    SELECT jsonb_agg(jsonb_build_object('id',id,'date',updated_on,'category',category,'blocked',blocked,'status',status)
      ORDER BY requested_on DESC,id DESC) FROM customer_block_status WHERE subscription=s.id
  ),'[]'::jsonb)
)
FROM subscriptions s JOIN contracts c ON c.id=s.contract_id
LEFT JOIN plan_assignments p ON p.subscription_id=s.id AND p.valid @> $2::date
LEFT JOIN LATERAL (
  SELECT jsonb_object_agg(kind,data||jsonb_build_object('date',effective_on,'updated_on',effective_on)) AS latest
  FROM (SELECT DISTINCT ON(kind) kind,data,effective_on FROM service_status_facts
    WHERE subscription=s.id AND effective_on<=$2 AND kind NOT IN ('selective-block','notice')
    ORDER BY kind,effective_on DESC,seq DESC) last_fact
) facts ON true
LEFT JOIN outage_details managed ON managed.id=(facts.latest->'outage'->>'incident')::uuid AND managed.subscription=s.id
WHERE c.billing_account_id=$1
ORDER BY s.created_on,s.id
