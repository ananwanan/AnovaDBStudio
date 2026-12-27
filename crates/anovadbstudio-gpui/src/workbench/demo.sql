BEGIN;
CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, city TEXT, note BLOB);
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), amount INTEGER NOT NULL, placed TEXT);
CREATE INDEX orders_by_customer ON orders(customer_id);
INSERT INTO customers VALUES (1,'林溪','杭州',NULL),(2,'Mira','Berlin',X'00FF'),(3,'许远','成都',NULL),(4,'Jules','Paris',NULL);
WITH RECURSIVE series(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM series WHERE n<326)
INSERT INTO orders SELECT n,1+n%4,100+(n*317)%2100,date('2026-01-01','+'||n||' days') FROM series;
CREATE VIEW large_orders AS SELECT * FROM orders WHERE amount>=1800;
COMMIT;
