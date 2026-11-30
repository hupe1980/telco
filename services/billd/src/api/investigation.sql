-- Select the pair and its availability in one database snapshot. A missing or
-- cancelled previous month never falls through to an older invoice.
WITH current_bill AS (
    SELECT * FROM bills WHERE id = $1
), pair AS (
    SELECT b.id, b.billing_account_id, b.number, b.sha256, b.net, b.vat, b.gross, b.prices, b.content,
           p.id AS prior_id, p.number AS prior_number, p.sha256 AS prior_hash,
           p.net AS prior_net, p.vat AS prior_vat, p.gross AS prior_gross, p.content AS prior_content,
           CASE
             WHEN b.kind = 'credit-note' OR EXISTS (SELECT FROM bills n WHERE n.cites = b.id) THEN 'cancelled'
             WHEN p.id IS NULL THEN 'first'
             WHEN EXISTS (SELECT FROM bills n WHERE n.cites = p.id) THEN 'cancelled'
             WHEN p.prices <> b.prices THEN 'basis'
             WHEN NOT EXISTS (SELECT FROM available_bill_replays r WHERE r.bill_id=b.id)
               OR NOT EXISTS (SELECT FROM available_bill_replays r WHERE r.bill_id=p.id) THEN 'retention'
             WHEN EXISTS (
                 SELECT FROM available_bill_replays r WHERE r.bill_id IN (b.id,p.id)
                 AND (coalesce(r.facts->'books','{}')='{}' OR EXISTS (
                     SELECT FROM jsonb_object_keys(r.facts->'books') book
                     WHERE NOT (book = ANY ($2::text[]))
                 ))
             ) THEN 'product'
           END AS refusal
    FROM current_bill b LEFT JOIN bills p ON p.billing_account_id=b.billing_account_id
      AND p.period=(b.period-interval '1 month')::date AND p.kind <> 'credit-note'
), lines AS (
    SELECT side.previous, line->>'kind' AS kind, line->>'item' AS item,
           line->>'label' AS label, (line->>'amount')::numeric AS amount,
           pos AS position, side.doc->'charges' AS charges, line->'charges' AS ids
    FROM pair CROSS JOIN LATERAL (VALUES (true,prior_content),(false,content)) side(previous,doc)
    CROSS JOIN LATERAL jsonb_array_elements(side.doc->'totals'->'lines') WITH ORDINALITY l(line,pos)
    WHERE refusal IS NULL
), changes AS (
    SELECT kind,item,coalesce(max(label) FILTER (WHERE NOT previous),max(label)) AS label,
           coalesce(sum(amount) FILTER (WHERE previous),0) AS old,
           coalesce(sum(amount) FILTER (WHERE NOT previous),0) AS new,
           array_agg(position ORDER BY position) FILTER (WHERE previous) AS old_lines,
           array_agg(position ORDER BY position) FILTER (WHERE NOT previous) AS new_lines
    FROM lines GROUP BY kind,item
), changed AS (
    SELECT * FROM changes WHERE old <> new
), proof AS (
    SELECT c.*, c.kind = 'discount' AND c.new_lines IS NULL AND coalesce((
        SELECT bool_and(coalesce(ch->>'kind' = 'advance'
            AND ch#>>'{charge,trace,discount_month,n}' = ch#>>'{charge,trace,discount_month,of}', false))
        FROM lines l CROSS JOIN LATERAL jsonb_array_elements_text(l.ids) AS ref(id)
        LEFT JOIN LATERAL jsonb_array_elements(l.charges) AS ch ON ch#>>'{charge,id}' = ref.id
        WHERE l.previous AND l.kind=c.kind AND l.item=c.item
    ), false) AS final_discount
    FROM changed c ORDER BY abs(c.new-c.old) DESC,c.kind,c.item LIMIT 33
), sums AS (
    SELECT coalesce(sum(old),0) AS prior_lines, coalesce(sum(new),0) AS current_lines
    FROM changes
), reviewed AS (
    SELECT pair.*, current_lines-prior_lines AS line_delta,
           coalesce(refusal, CASE
             WHEN prior_lines <> CASE prices WHEN 'net' THEN prior_net ELSE prior_gross END
               OR current_lines <> CASE prices WHEN 'net' THEN net ELSE gross END
               OR prior_net+prior_vat <> prior_gross OR net+vat <> gross
               OR EXISTS (
                   SELECT FROM (VALUES (content,net,vat,gross),
                                       (prior_content,prior_net,prior_vat,prior_gross)) AS side(doc,n,v,g)
                   WHERE (doc->'totals' @> jsonb_build_object('prices',prices,
                            'net',round(n,2)::text,'vat',round(v,2)::text,'gross',round(g,2)::text))
                         IS NOT TRUE
               ) THEN 'totals'
             WHEN (SELECT count(*) FROM proof)>32 THEN 'size'
           END) AS reason
    FROM pair CROSS JOIN sums
)
SELECT jsonb_build_object(
    'current',id,'number',number,'seal',sha256,'previous',prior_id,'previous_number',prior_number,
    'previous_seal',prior_hash,'prices',prices,
    'refusal',reason,
    'reconciliation', CASE WHEN reason IS NULL THEN jsonb_build_object(
        'previous_gross',prior_gross::text,'current_gross',gross::text,'position_delta',line_delta::text,
        'additional_vat_delta',CASE WHEN prices='net' THEN (vat-prior_vat)::text END) END,
    'gross_delta', CASE WHEN reason IS NULL THEN (gross-prior_gross)::text END,
    'changes', CASE WHEN reason IS NULL THEN
        coalesce((SELECT jsonb_agg(jsonb_build_object('kind',kind,'label',label,'before',old::text,
          'after',new::text,'delta',(new-old)::text,'old_lines',coalesce(old_lines,'{}'),
          'new_lines',coalesce(new_lines,'{}'),'final_discount',final_discount)
          ORDER BY abs(new-old) DESC,kind,item) FROM proof),'[]'::jsonb)
        ELSE '[]'::jsonb END)
FROM reviewed
