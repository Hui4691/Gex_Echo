CREATE TABLE rule_set(
 k TEXT NOT NULL, seq INTEGER NOT NULL REFERENCES event(seq), reason TEXT NOT NULL,
 command TEXT NOT NULL UNIQUE, seal TEXT NOT NULL, PRIMARY KEY(k,seq)
);
CREATE TABLE rule_period(
 k TEXT NOT NULL, seq INTEGER NOT NULL, start_at INTEGER NOT NULL, end_at INTEGER,
 version INTEGER REFERENCES memory(version),
 PRIMARY KEY(k,seq,start_at), CHECK(end_at IS NULL OR end_at>start_at),
 FOREIGN KEY(k,seq) REFERENCES rule_set(k,seq) DEFERRABLE INITIALLY DEFERRED
);
-- Periods precede their seal inside one transaction. No later append to a sealed set.
CREATE TRIGGER period_guard BEFORE INSERT ON rule_period BEGIN
 SELECT RAISE(ABORT,'SEALED') WHERE EXISTS (SELECT 1 FROM rule_set WHERE k=NEW.k AND seq>=NEW.seq);
 SELECT RAISE(ABORT,'WRONG_KEY') WHERE NEW.version IS NOT NULL AND NOT EXISTS (
 SELECT 1 FROM memory_identity WHERE version=NEW.version AND business_key=NEW.k);
 SELECT RAISE(ABORT,'OVERLAP') WHERE EXISTS (
 SELECT 1 FROM rule_period WHERE k=NEW.k AND seq=NEW.seq
 AND (NEW.end_at IS NULL OR start_at<NEW.end_at) AND (end_at IS NULL OR NEW.start_at<end_at));
END;
CREATE TABLE basis_pin(
 task TEXT NOT NULL, gen INTEGER NOT NULL, as_of_seq INTEGER NOT NULL REFERENCES event(seq),
 effective_at INTEGER NOT NULL, zone TEXT NOT NULL, digest TEXT NOT NULL, versions TEXT NOT NULL,
 PRIMARY KEY(task,gen), FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE impact_node(
 node TEXT PRIMARY KEY, task TEXT NOT NULL, gen INTEGER NOT NULL, gate INTEGER NOT NULL,
 FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE impact_edge(
 src TEXT NOT NULL REFERENCES impact_node, dst TEXT NOT NULL REFERENCES impact_node,
 reason TEXT NOT NULL, since_seq INTEGER NOT NULL REFERENCES event(seq),
 PRIMARY KEY(src,dst,since_seq), CHECK(src<>dst)
);
CREATE TABLE impact_end(
 src TEXT NOT NULL, dst TEXT NOT NULL, since_seq INTEGER NOT NULL,
 until_seq INTEGER NOT NULL REFERENCES event(seq), PRIMARY KEY(src,dst,since_seq),
 FOREIGN KEY(src,dst,since_seq) REFERENCES impact_edge(src,dst,since_seq), CHECK(until_seq>since_seq)
);
CREATE INDEX impact_dst ON impact_edge(dst,since_seq);
CREATE TABLE impact_notice(
 cause TEXT NOT NULL REFERENCES impact_node, seq INTEGER NOT NULL REFERENCES event,
 task TEXT NOT NULL, earliest INTEGER NOT NULL, PRIMARY KEY(cause,seq,task)
);

-- In-memory rehearsal only. Simulated children cannot run as actual jobs.
CREATE TABLE split_reservation(
 root TEXT NOT NULL, gen INTEGER NOT NULL, actor TEXT NOT NULL, request TEXT NOT NULL,
 selection TEXT NOT NULL UNIQUE, scope TEXT NOT NULL, PRIMARY KEY(root,gen),
 UNIQUE(actor,request), FOREIGN KEY(root,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE split_child(
 id TEXT PRIMARY KEY, selection TEXT NOT NULL REFERENCES split_reservation(selection),
 start INTEGER NOT NULL CHECK(start IN (1,2))
);
