# REST catalog spike, December 27, 2026

Run `cargo test --offline --locked -p opensnow-mcp --test attach rest_spike`
with loopback access. The first pass used local storage only. The completed
spike below passed with the cached OpenDAL crate before the storage change.

1. Both 0.11.0 crates built against the vendored Iceberg patch.
   IcebergCatalogProvider registered the real REST client in a fresh
   SessionContext. The dependency tree has one Iceberg and one rustls.
2. OpenDalResolvingStorageFactory read the fixture's local `file://`
   manifests and Parquet files through the REST path. Use file URIs
   for the resolver. Its scheme lookup requires a URL.
3. The stand-in required the delegation header. Load-table returned flat
   S3 keys, a session token and a loopback endpoint. The test checked
   FileIO's config. Both SELECTs fetched their manifest list from that
   endpoint. The server required a signed GET with the temporary key ID
   and session token, and rejected any catalog token on that request.
   No cloud service took part.
4. SELECT returned one row, then two after a separate append. No refresh
   occurred between statements. Refresh is for changes to the table list.

The upstream schema provider flattens namespace components and exposes
write operations. The product uses DataFusion's schema extension point.
It creates a static Iceberg provider on each lookup. This keeps a current
snapshot and preserves namespace boundaries without a remote write path.
