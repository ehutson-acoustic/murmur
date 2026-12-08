.PHONY: app install run cli test clean

app:            ## Build build/Murmur.app
	scripts/build-app.sh

install:        ## Build and copy to ~/Applications
	scripts/build-app.sh --install

run: app        ## Build and open the app
	open build/Murmur.app

cli:            ## Build the command-line tool (target/release/murmur-cli)
	cargo build --release -p murmur-core

test:
	cargo test --release
	cargo clippy --release -- -D warnings

clean:
	rm -rf build target app/.build
