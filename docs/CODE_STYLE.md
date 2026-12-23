# Code Style

SWS uses the default configuration of `rustfmt`.

## cargo fmt

Run the same command as CI:

```sh
cargo fmt --all -- --check tests/*.rs
```

> **NOTE**: If you are using `rust-analyzer`, you can add the following two lines in your `settings.json` to make sure the features get taken into account when checking the project:
>
> ```json
>  "rust-analyzer.cargo.features": ["all"],
>  "rust-analyzer.check.features": ["all"],
> ```
