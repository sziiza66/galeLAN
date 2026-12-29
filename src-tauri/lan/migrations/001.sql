-- Local publications and subscriber data deliberately have separate tables.
CREATE TABLE repository (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    uuid BLOB NOT NULL UNIQUE CHECK(length(uuid) = 16)
) STRICT;

CREATE TABLE packages (
    uuid BLOB PRIMARY KEY CHECK(length(uuid) = 16),
    game TEXT NOT NULL,
    name TEXT NOT NULL COLLATE NOCASE,
    UNIQUE(game, name)
) STRICT;

CREATE TABLE versions (
    uuid BLOB PRIMARY KEY CHECK(length(uuid) = 16),
    package_uuid BLOB NOT NULL REFERENCES packages(uuid),
    version TEXT NOT NULL,
    sha256 TEXT NOT NULL CHECK(length(sha256) = 64),
    size INTEGER NOT NULL CHECK(size > 0),
    UNIQUE(package_uuid, sha256)
) STRICT;

CREATE TABLE profiles (
    uuid BLOB PRIMARY KEY CHECK(length(uuid) = 16),
    game TEXT NOT NULL,
    name TEXT NOT NULL,
    head INTEGER NOT NULL CHECK(head > 0),
    mod_count INTEGER NOT NULL CHECK(mod_count >= 0)
) STRICT;

CREATE TABLE revisions (
    profile_uuid BLOB NOT NULL REFERENCES profiles(uuid),
    revision INTEGER NOT NULL CHECK(revision > 0),
    manifest TEXT NOT NULL CHECK(json_valid(manifest)),
    PRIMARY KEY (profile_uuid, revision)
) STRICT;

CREATE TABLE subscriptions (
    repository_uuid BLOB NOT NULL CHECK(length(repository_uuid) = 16),
    profile_uuid BLOB NOT NULL CHECK(length(profile_uuid) = 16),
    revision INTEGER NOT NULL CHECK(revision > 0),
    manifest TEXT NOT NULL CHECK(json_valid(manifest)),
    PRIMARY KEY (repository_uuid, profile_uuid)
) STRICT;
