-- tags=postgres
-- exclude=cockroachdb,postgres9,postgres11,postgres12,postgres13,postgres14

CREATE TABLE "A" (
    id INTEGER PRIMARY KEY,
    a INTEGER NOT NULL,
    b TEXT,
    c TEXT
);

CREATE UNIQUE INDEX "A_a_b_key" ON "A" (a, b) NULLS NOT DISTINCT;
CREATE UNIQUE INDEX "A_c_key" ON "A" (c) NULLS NOT DISTINCT;
/*
generator js {
  provider = "prisma-client"
}

datasource db {
  provider = "postgresql"
}

model A {
  id Int     @id
  a  Int
  b  String?
  c  String?

  @@unique([a, b], nullsNotDistinct: true)
  @@unique([c], nullsNotDistinct: true)
}
*/
