-- konto's own database beside telco's, for `just dev` and `just demo` only.
CREATE ROLE konto LOGIN PASSWORD 'konto' NOSUPERUSER NOCREATEDB NOCREATEROLE;
CREATE DATABASE konto OWNER konto;
