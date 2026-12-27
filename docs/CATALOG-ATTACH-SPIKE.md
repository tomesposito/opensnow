# REST catalog spike, December 27, 2026

Run `cargo test --offline -p opensnow-mcp --test attach rest_spike` with
loopback access. The test passed before the control plane changes.

1. The real REST 0.11.0 client compiled against the workspace Iceberg
   patch. IcebergCatalogProvider registered it in a fresh SessionContext.
2. The REST path read local files with LocalFsStorageFactory. The offline
   index and archive cache lack iceberg-storage-opendal 0.11.0, so the
   resolving factory itself remains unverified.
3. The server checked the delegation header. Its flat s3.session-token
   reached the loaded table's FileIO config. This proves propagation only.
   No cloud requests were made.
4. SELECT returned one row, then two after a separate append. No refresh
   occurred between statements. Refresh is for changes to the table list.

The upstream schema provider flattens namespace components and exposes
write operations. Use the DataFusion schema extension point with static
Iceberg providers created on lookup to preserve namespace boundaries,
load a current snapshot and keep the remote catalog out of write plans.
