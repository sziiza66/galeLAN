-- Local state only. The corresponding secret is kept in the OS vault.
CREATE TABLE device (
    row_id INTEGER PRIMARY KEY CHECK(row_id=1),
    card TEXT NOT NULL CHECK(json_valid(card))
) STRICT;
CREATE TABLE groups (
    id BLOB PRIMARY KEY CHECK(length(id)=16),
    data TEXT NOT NULL CHECK(json_valid(data)),
    active INTEGER NOT NULL CHECK(active IN (0,1))
) STRICT;
CREATE UNIQUE INDEX one_active_group ON groups(active) WHERE active=1;
CREATE TABLE endpoints (
    group_id BLOB NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    peer BLOB NOT NULL,
    address TEXT NOT NULL,
    PRIMARY KEY (group_id,peer)
) STRICT;
CREATE TABLE removals (
    group_id BLOB NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    peer BLOB NOT NULL,
    card TEXT NOT NULL CHECK(json_valid(card)),
    proof TEXT NOT NULL CHECK(json_valid(proof)),
    PRIMARY KEY (group_id,peer)
) STRICT;
