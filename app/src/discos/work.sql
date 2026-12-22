CREATE TABLE IF NOT EXISTS discos_work(
    source TEXT PRIMARY KEY, fetch TEXT NOT NULL, owner TEXT NOT NULL,
    expires INTEGER NOT NULL, cursor TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS discos_stage(
    source TEXT NOT NULL, resource TEXT NOT NULL, id TEXT NOT NULL, kind TEXT NOT NULL,
    attrs TEXT NOT NULL, relations TEXT NOT NULL,
    PRIMARY KEY(source,resource,id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS discos_archive_stage(
    source TEXT NOT NULL, seq INTEGER NOT NULL, payload BLOB NOT NULL,
    PRIMARY KEY(source,seq)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS discos_pause(
    id INTEGER PRIMARY KEY CHECK(id=1), until_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS discos_resource(
    source TEXT NOT NULL, resource TEXT NOT NULL, discos_id TEXT NOT NULL, kind TEXT NOT NULL,
    attributes TEXT NOT NULL, relations TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY(source,resource,discos_id)
) WITHOUT ROWID;
