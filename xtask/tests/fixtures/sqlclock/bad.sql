-- Must-fail fixture for check-sql-clock.
SELECT * FROM telco.contracts WHERE termination_effective_on < current_date;
INSERT INTO telco.facts (recorded_at) VALUES (now());
INSERT INTO telco.facts (recorded_at) VALUES (clock_timestamp());
