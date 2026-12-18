-- 固定试跑项目，正式版本按 (环境, 项目, 任务) 复合键隔离。
CREATE TABLE IF NOT EXISTS attempt(
  task TEXT NOT NULL, gen INTEGER NOT NULL, gate INTEGER NOT NULL CHECK(gate BETWEEN 1 AND 4),
  state TEXT NOT NULL, retries INTEGER NOT NULL CHECK(retries BETWEEN 0 AND 2),
  head INTEGER NOT NULL DEFAULT 1 CHECK(head IN (0,1)),
  valid INTEGER NOT NULL DEFAULT 1 CHECK(valid IN (0,1)),
  body TEXT NOT NULL, seal TEXT NOT NULL, packet TEXT, rev INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(task,gen), CHECK(head=0 OR valid=1)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_head ON attempt(task) WHERE head=1;
CREATE UNIQUE INDEX IF NOT EXISTS one_valid_gate ON attempt(task,gate) WHERE valid=1;

CREATE TABLE IF NOT EXISTS job(
  task TEXT NOT NULL, gen INTEGER NOT NULL, phase TEXT NOT NULL CHECK(phase IN ('W','R1','R2')),
  status TEXT NOT NULL DEFAULT 'OPEN' CHECK(status IN ('OPEN','DONE','VOID')),
  fence INTEGER NOT NULL DEFAULT 0, deadline INTEGER NOT NULL DEFAULT 0, result TEXT,
  PRIMARY KEY(task,gen,phase), FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_action ON job(task) WHERE status='OPEN';

CREATE TABLE IF NOT EXISTS challenge(
  nonce TEXT PRIMARY KEY, task TEXT NOT NULL, gen INTEGER NOT NULL, rev INTEGER NOT NULL,
  expires INTEGER NOT NULL, packet TEXT NOT NULL, action TEXT NOT NULL,
  picks TEXT NOT NULL, reason TEXT NOT NULL,
  FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE IF NOT EXISTS decision(
  request TEXT PRIMARY KEY, nonce TEXT UNIQUE NOT NULL REFERENCES challenge(nonce),
  packet TEXT NOT NULL UNIQUE
);

-- 仅保存本人明确指定跨需求复用的条目。按 attempt.valid 撤销其适用性，记录永远保留。
CREATE TABLE IF NOT EXISTS memory(
  version INTEGER PRIMARY KEY AUTOINCREMENT, task TEXT NOT NULL, gen INTEGER NOT NULL,
  k TEXT NOT NULL, v TEXT NOT NULL, UNIQUE(task,gen,k),
  FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);

-- 新单才绑定路径。两端可要求扩大审阅，授权的最少次数由发起人指定。
CREATE TABLE IF NOT EXISTS review_path(
  task TEXT PRIMARY KEY, minimum INTEGER NOT NULL, required INTEGER NOT NULL,
  trial INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS trial_decision(
  request TEXT PRIMARY KEY, nonce TEXT UNIQUE NOT NULL REFERENCES challenge(nonce),
  packet TEXT NOT NULL UNIQUE
);

-- 原始编号和决定内容只追加。业务键可由负责人补认，未归类的旧编号留在原单。
CREATE TABLE IF NOT EXISTS memory_identity(
  version INTEGER PRIMARY KEY REFERENCES memory(version),
  business_key TEXT NOT NULL, replaces INTEGER REFERENCES memory(version)
);
CREATE TABLE IF NOT EXISTS memory_revocation(
  version INTEGER PRIMARY KEY REFERENCES memory(version), reason TEXT NOT NULL
);
-- 重审时保留上一次正式链的引用，候选分支不进入其他任务的视图。
CREATE TABLE IF NOT EXISTS amendment(
  task TEXT PRIMARY KEY, source TEXT NOT NULL, prior_gen INTEGER NOT NULL, detail TEXT NOT NULL,
  FOREIGN KEY(task,prior_gen) REFERENCES attempt(task,gen)
);
CREATE TABLE IF NOT EXISTS retained_attempt(
  task TEXT NOT NULL REFERENCES amendment(task) ON DELETE CASCADE, gen INTEGER NOT NULL,
  PRIMARY KEY(task,gen), FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE TABLE IF NOT EXISTS memory_carry(
  version INTEGER PRIMARY KEY REFERENCES memory(version), task TEXT NOT NULL, gen INTEGER NOT NULL,
  FOREIGN KEY(task,gen) REFERENCES attempt(task,gen)
);
CREATE VIEW IF NOT EXISTS published_memory AS
  SELECT m.version,m.task,m.gen,coalesce(i.business_key,m.k) AS k,m.v
    FROM memory m LEFT JOIN memory_carry c USING(version)
    JOIN attempt a ON a.task=m.task AND a.gen=coalesce(c.gen,m.gen)
    LEFT JOIN memory_identity i USING(version)
    LEFT JOIN amendment b ON b.task=m.task
    LEFT JOIN retained_attempt r ON r.task=m.task AND r.gen=a.gen
    WHERE (r.gen IS NOT NULL OR (a.valid=1 AND (b.task IS NULL OR m.gen<=b.prior_gen)))
      AND NOT EXISTS (SELECT 1 FROM memory_revocation WHERE version=m.version)
      AND (i.version IS NOT NULL OR m.k NOT GLOB 'D[0-9]*');
