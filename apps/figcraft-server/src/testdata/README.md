# Test data

- `accounts-test-key.pk8`: an RSA 2048 private key (PKCS#8, DER) made for these tests with
  `openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -outform DER`. It signs the access
  tokens `accounts_tests.rs` presents, as an identity provider would; it protects nothing. Our own
  work, under the repository's licences.
