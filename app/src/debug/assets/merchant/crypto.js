// Match the Apple adapter's two public cryptographic primitives on older System WebViews.
// All protocol parsing, key selection and freshness checks stay in the bundled verifier.
function encodePublicBytes(value) {
  const bytes = new Uint8Array(value);
  let raw = "";
  for (let i = 0; i < bytes.length; i += 8192) raw += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(raw);
}
function decodePublicBytes(value) {
  return Uint8Array.from(atob(value), c => c.charCodeAt(0));
}
const merchantCrypto = {subtle: {
  async importKey(format, raw, algorithm, extractable, usages) {
    if (format !== "raw" || algorithm !== "Ed25519" || extractable || usages.length !== 1 || usages[0] !== "verify") throw Error("unsupported_key");
    return encodePublicBytes(raw);
  },
  async verify(algorithm, key, signature, message) {
    if (algorithm !== "Ed25519") throw Error("unsupported_signature");
    return MerchantPublicCrypto.verify(key, encodePublicBytes(message), encodePublicBytes(signature));
  },
  async digest(algorithm, bytes) {
    if (algorithm !== "SHA-256") throw Error("unsupported_digest");
    return decodePublicBytes(MerchantPublicCrypto.digest(encodePublicBytes(bytes))).buffer;
  }
}};
