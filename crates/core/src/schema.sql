CREATE TABLE project(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  rev INTEGER NOT NULL DEFAULT 0,
  deleted_rev INTEGER
) STRICT;

-- tags: separati da virgola. files: percorsi separati da a capo.
CREATE TABLE node(
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES project(id),
  parent_id INTEGER REFERENCES node(id),
  pos REAL NOT NULL,
  title TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  status INTEGER NOT NULL DEFAULT 0 CHECK(status BETWEEN 0 AND 4),
  prio INTEGER NOT NULL DEFAULT 0 CHECK(prio BETWEEN 0 AND 4),
  due TEXT,
  kind TEXT NOT NULL DEFAULT 'task',
  who TEXT NOT NULL DEFAULT '',
  tags TEXT NOT NULL DEFAULT '',
  files TEXT NOT NULL DEFAULT '',
  leaf_total INTEGER NOT NULL DEFAULT 1,
  leaf_done INTEGER NOT NULL DEFAULT 0,
  rev INTEGER NOT NULL,
  deleted_rev INTEGER
) STRICT;
CREATE INDEX node_tree ON node(project_id,parent_id,pos) WHERE deleted_rev IS NULL;
CREATE INDEX node_rev  ON node(project_id,rev);
CREATE INDEX node_due  ON node(project_id,due)
  WHERE due IS NOT NULL AND status<3 AND deleted_rev IS NULL;

CREATE TABLE dep(
  node_id INTEGER NOT NULL REFERENCES node(id),
  on_id   INTEGER NOT NULL REFERENCES node(id),
  PRIMARY KEY(node_id,on_id),
  CHECK(node_id<>on_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX dep_on ON dep(on_id);

-- undoes: id della modifica annullata da questa. undone: 1 se annullata.
CREATE TABLE change(
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES project(id),
  rev INTEGER NOT NULL,
  actor TEXT NOT NULL,
  at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  op TEXT NOT NULL,
  inverse TEXT NOT NULL,
  undoes INTEGER REFERENCES change(id),
  undone INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX change_rev ON change(project_id,rev);

CREATE TABLE proposal(
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES project(id),
  base_rev INTEGER NOT NULL,
  actor TEXT NOT NULL,
  ops TEXT NOT NULL
) STRICT;

CREATE VIRTUAL TABLE node_fts USING fts5(
  title, note, content='node', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER node_ai AFTER INSERT ON node BEGIN
  INSERT INTO node_fts(rowid,title,note) VALUES(new.id,new.title,new.note);
END;
CREATE TRIGGER node_ad AFTER DELETE ON node BEGIN
  INSERT INTO node_fts(node_fts,rowid,title,note)
  VALUES('delete',old.id,old.title,old.note);
END;
CREATE TRIGGER node_au AFTER UPDATE OF title,note ON node BEGIN
  INSERT INTO node_fts(node_fts,rowid,title,note)
  VALUES('delete',old.id,old.title,old.note);
  INSERT INTO node_fts(rowid,title,note) VALUES(new.id,new.title,new.note);
END;
PRAGMA user_version=1;
