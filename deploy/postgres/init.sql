-- One role pair per service (development passwords; a deployment sets its own).
-- The owner applies its service's schema and owns its objects; the runtime role logs
-- in, reads and writes the rows the owner grants it, and owns nothing. Neither has any
-- right on the other service's schema.
CREATE ROLE contractd_owner LOGIN PASSWORD 'contractd_owner' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE contractd_app   LOGIN PASSWORD 'contractd_app'   NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE billd_owner     LOGIN PASSWORD 'billd_owner'     NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE billd_app       LOGIN PASSWORD 'billd_app'       NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE accountingd_owner LOGIN PASSWORD 'accountingd_owner' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE accountingd_app LOGIN PASSWORD 'accountingd_app' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE chargingd_owner LOGIN PASSWORD 'chargingd_owner' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE chargingd_app LOGIN PASSWORD 'chargingd_app' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE usaged_owner LOGIN PASSWORD 'usaged_owner' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE ROLE usaged_app LOGIN PASSWORD 'usaged_app' NOSUPERUSER NOCREATEDB NOCREATEROLE;
GRANT CREATE ON DATABASE telco TO contractd_owner, billd_owner, accountingd_owner, chargingd_owner, usaged_owner;
CREATE EXTENSION IF NOT EXISTS btree_gist;
CREATE EXTENSION IF NOT EXISTS pg_trgm;
