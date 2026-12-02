-- tags=postgres
-- exclude=cockroachdb

CREATE TABLE "Order" (
    id INTEGER PRIMARY KEY,
    amount INTEGER NOT NULL,
    status TEXT NOT NULL
);

ALTER TABLE "Order" ADD CONSTRAINT "Order_status_check" CHECK (status IN ('open', 'closed')) NOT VALID;
COMMENT ON CONSTRAINT "Order_status_check" ON "Order" IS 'prisma:check status IN (''open'', ''closed'')';
ALTER TABLE "Order" ADD CONSTRAINT "hand_written" CHECK (amount >= 0);

CREATE TABLE "Line" (
    id INTEGER PRIMARY KEY,
    qty INTEGER NOT NULL
);

ALTER TABLE "Line" ADD CONSTRAINT "Line_qty_check" CHECK (qty > 0);
COMMENT ON CONSTRAINT "Line_qty_check" ON "Line" IS 'prisma:check qty > 0';
/*
generator js {
  provider = "prisma-client"
}

datasource db {
  provider = "postgresql"
}

model Line {
  id  Int @id
  qty Int

  @@check(raw("qty > 0"), map: "Line_qty_check")
}

/// This table contains check constraints and requires additional setup for migrations. Visit https://pris.ly/d/check-constraints for more info.
model Order {
  id     Int    @id
  amount Int
  status String

  @@check(raw("status IN ('open', 'closed')"), map: "Order_status_check", notValid: true)
}
*/
