# CI starts the test here; it lives with the scripts in tyller-pty-core.
exec fish --no-config (dirname (status filename))/../../../../crates/tyller-pty-core/src/scripts/init.test.fish
