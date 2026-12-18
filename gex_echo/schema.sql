-- A file is bound to one environment and one project at creation.
CREATE TABLE IF NOT EXISTS deployment (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL,
 scope TEXT NOT NULL, boot TEXT NOT NULL, routes TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS task (
 id TEXT PRIMARY KEY, origin TEXT NOT NULL, version TEXT NOT NULL, policy TEXT NOT NULL,
 paused TEXT, config TEXT NOT NULL, created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS binding (
 actor TEXT NOT NULL, external_id TEXT NOT NULL, task TEXT NOT NULL REFERENCES task,
 PRIMARY KEY(actor, external_id)
);
CREATE TABLE IF NOT EXISTS ticket (
 digest TEXT PRIMARY KEY, recipient TEXT NOT NULL, task TEXT NOT NULL REFERENCES task, expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS request (
 actor TEXT NOT NULL, id TEXT NOT NULL, digest TEXT NOT NULL, response TEXT NOT NULL,
 PRIMARY KEY(actor,id)
);
CREATE TABLE IF NOT EXISTS event (
 seq INTEGER PRIMARY KEY, task TEXT NOT NULL REFERENCES task, gen INTEGER NOT NULL,
 gate INTEGER NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL, detail TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS outbox (
 event INTEGER NOT NULL REFERENCES event, destination TEXT NOT NULL,
 tries INTEGER NOT NULL DEFAULT 0, due INTEGER NOT NULL, delivered INTEGER,
 PRIMARY KEY(event,destination)
);
CREATE TABLE IF NOT EXISTS object (
 hash TEXT PRIMARY KEY, content BLOB NOT NULL CHECK(length(content)>0)
);
CREATE TABLE IF NOT EXISTS invocation (
 id TEXT PRIMARY KEY, task TEXT NOT NULL, gen INTEGER NOT NULL, phase TEXT NOT NULL, fence INTEGER NOT NULL,
 context TEXT NOT NULL, manifest TEXT NOT NULL, feedback TEXT, UNIQUE(task,gen,phase,fence),
 FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE IF NOT EXISTS call_record (
 response_id TEXT PRIMARY KEY, constraint_hash TEXT NOT NULL, execution TEXT NOT NULL REFERENCES invocation
);
CREATE TABLE IF NOT EXISTS projection (
 task TEXT NOT NULL, gen INTEGER NOT NULL, k TEXT NOT NULL, version INTEGER NOT NULL,
 PRIMARY KEY(task,gen,k), FOREIGN KEY(task,gen) REFERENCES attempt(task,gen),
 FOREIGN KEY(version) REFERENCES memory(version)
);
