-- Disposable MySQL/MariaDB fixture: allow normal DML but not TRIGGER.
CREATE USER 'anovadbstudio_grid_limited'@'%' IDENTIFIED BY 'anovadbstudio_grid_fixture_password';
GRANT SELECT, INSERT, UPDATE, DELETE ON `anovadbstudio\_test`.* TO 'anovadbstudio_grid_limited'@'%';
