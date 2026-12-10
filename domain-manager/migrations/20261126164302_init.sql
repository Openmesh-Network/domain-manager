CREATE TABLE IF NOT EXISTS domains (
    id BIGSERIAL PRIMARY KEY,
    name VARCHAR(255) NOT NULL UNIQUE,
    type VARCHAR(6) NOT NULL DEFAULT 'NATIVE',
    master VARCHAR(128),
    last_check BIGINT,
    notified_serial BIGINT,
    account VARCHAR(40)
);

CREATE TABLE IF NOT EXISTS records (
    id BIGSERIAL PRIMARY KEY,
    domain_id BIGINT NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    name VARCHAR(255) NOT NULL,
    type VARCHAR(10) NOT NULL,
    content TEXT NOT NULL,
    ttl BIGINT NOT NULL DEFAULT 3600,
    prio INTEGER NOT NULL DEFAULT 0,
    change_date BIGINT NOT NULL DEFAULT 0,
    disabled BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE INDEX IF NOT EXISTS records_name_type_idx ON records (name, type);
CREATE INDEX IF NOT EXISTS records_domain_id_idx ON records (domain_id);

CREATE TABLE IF NOT EXISTS owners (
    name VARCHAR(255) PRIMARY KEY,
    owner TEXT NOT NULL
);

-- CoreDNS runs as xnode-dns and only needs to read the pdsql tables.
GRANT USAGE ON SCHEMA public TO "xnode-dns";
GRANT SELECT ON domains, records TO "xnode-dns";
