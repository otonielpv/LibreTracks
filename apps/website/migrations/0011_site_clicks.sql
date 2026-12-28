-- Daily totals of clicks on download and store links of the public website
-- (functions/api/site/). One row is a counter, never a visit: there is no
-- visitor, IP, country, user agent or time of day to store.
CREATE TABLE site_clicks (
  day TEXT NOT NULL,              -- 'YYYY-MM-DD', UTC
  path TEXT NOT NULL,             -- page the click happened on
  source TEXT NOT NULL,           -- page of this site that led to a download page, or ''
  target TEXT NOT NULL,
  clicks INTEGER NOT NULL,
  PRIMARY KEY (day, path, source, target)
) WITHOUT ROWID;
