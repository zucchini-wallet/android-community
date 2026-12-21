var MerchantProtocol = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);

  // ../open-zcash-merchant-payments/src/index.js
  var index_exports = {};
  __export(index_exports, {
    ProtocolError: () => ProtocolError,
    assertCheckpoint: () => assertCheckpoint,
    parsePaymentUri: () => parsePaymentUri,
    strictJSON: () => strictJSON,
    validateMerchantRecord: () => merchant,
    validateRegistryPayload: () => registry,
    verifyInvoice: () => verifyInvoice,
    verifyRegistrationProof: () => verifyRegistrationProof,
    verifyRegistry: () => verifyRegistry
  });

  // ../open-zcash-merchant-payments/src/encoding.js
  var ProtocolError = class extends Error {
    constructor(code) {
      super(code);
      this.name = "ProtocolError";
      this.code = code;
    }
  };
  function requireThat(condition, code) {
    if (!condition) throw new ProtocolError(code);
  }
  var utf8 = (s) => new TextEncoder().encode(s);
  var text = (b) => {
    try {
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(b);
    } catch {
      throw new ProtocolError("invalid_utf8");
    }
  };
  function b64(bytes) {
    let str = "";
    for (const byte of bytes) str += String.fromCharCode(byte);
    return btoa(str).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
  }
  function unb64(s, size) {
    requireThat(typeof s === "string" && /^[A-Za-z0-9_-]+$/.test(s), "invalid_base64url");
    let bytes;
    try {
      bytes = Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
    } catch {
      throw new ProtocolError("invalid_base64url");
    }
    requireThat(b64(bytes) === s && (size === void 0 || bytes.length === size), "invalid_base64url");
    return bytes;
  }
  async function digest(bytes) {
    return b64(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
  }
  function freeze(value) {
    if (value && typeof value === "object") {
      for (const v of Object.values(value)) freeze(v);
      Object.freeze(value);
    }
    return value;
  }
  function strictJSON(input, maxBytes = 32768) {
    requireThat(typeof input === "string" && utf8(input).length <= maxBytes, "json_size");
    let i = 0;
    const ws = () => {
      while (/[\x20\t\n\r]/.test(input[i] ?? "") && i < input.length) i++;
    };
    const str = () => {
      const start = i++;
      while (i < input.length) {
        const c = input[i++];
        if (c === "\\") {
          i++;
          continue;
        }
        if (c === '"') {
          let result2;
          try {
            result2 = JSON.parse(input.slice(start, i));
          } catch {
            throw new ProtocolError("invalid_json");
          }
          requireThat(!/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(result2), "invalid_unicode");
          return result2;
        }
      }
      throw new ProtocolError("invalid_json");
    };
    function value(depth) {
      requireThat(depth <= 32, "json_depth");
      ws();
      const c = input[i];
      if (c === '"') return str();
      if (c === "{") {
        i++;
        ws();
        const result2 = /* @__PURE__ */ Object.create(null);
        const keys = /* @__PURE__ */ new Set();
        if (input[i] === "}") {
          i++;
          return result2;
        }
        while (true) {
          requireThat(input[i] === '"', "invalid_json");
          const key = str();
          requireThat(!keys.has(key), "duplicate_json_key");
          keys.add(key);
          ws();
          requireThat(input[i++] === ":", "invalid_json");
          result2[key] = value(depth + 1);
          ws();
          const end = input[i++];
          if (end === "}") return result2;
          requireThat(end === ",", "invalid_json");
          ws();
        }
      }
      if (c === "[") {
        i++;
        ws();
        const result2 = [];
        if (input[i] === "]") {
          i++;
          return result2;
        }
        while (true) {
          result2.push(value(depth + 1));
          ws();
          const end = input[i++];
          if (end === "]") return result2;
          requireThat(end === ",", "invalid_json");
          ws();
        }
      }
      for (const [literal, v] of [["true", true], ["false", false], ["null", null]]) {
        if (input.startsWith(literal, i)) {
          i += literal.length;
          return v;
        }
      }
      const match = input.slice(i).match(/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/);
      requireThat(match, "invalid_json");
      i += match[0].length;
      const n = Number(match[0]);
      requireThat(Number.isFinite(n), "invalid_number");
      return n;
    }
    const result = value(0);
    ws();
    requireThat(i === input.length, "invalid_json");
    return result;
  }

  // ../open-zcash-merchant-payments/src/validation.js
  function shape(v, required, optional = []) {
    requireThat(v && typeof v === "object" && !Array.isArray(v), "invalid_object");
    requireThat(required.every((k) => Object.hasOwn(v, k)) && Object.keys(v).every((k) => required.includes(k) || optional.includes(k)), "invalid_fields");
  }
  function string(v, max = 128, pattern) {
    requireThat(typeof v === "string" && v.length > 0 && utf8(v).length <= max && (!pattern || pattern.test(v)), "invalid_string");
  }
  function id(v) {
    string(v, 64, /^[a-z0-9][a-z0-9-]*$/);
  }
  function kid(v) {
    string(v, 64, /^[A-Za-z0-9_-]+$/);
  }
  function timestamp(v) {
    requireThat(Number.isSafeInteger(v) && v >= 0, "invalid_timestamp");
  }
  function network(v) {
    requireThat(v === "mainnet" || v === "testnet", "invalid_network");
  }
  function origin(v) {
    string(v, 253, /^https:\/\/[a-z0-9.-]+$/);
    const url = new URL(v);
    requireThat(url.origin === v && url.hostname.includes(".") && !/^[0-9.]+$/.test(url.hostname), "invalid_origin");
    requireThat(url.hostname.split(".").every((part) => part.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(part)), "invalid_origin");
  }
  function list(v, min, max) {
    requireThat(Array.isArray(v) && v.length >= min && v.length <= max, "invalid_list");
  }
  function unique(v) {
    requireThat(new Set(v).size === v.length, "duplicate_entry");
  }
  function merchant(v) {
    shape(v, ["version", "id", "name", "origins", "status", "paymentKeys"]);
    requireThat(v.version === 1, "unsupported_version");
    id(v.id);
    string(v.name, 80);
    requireThat(!/[\p{Cc}\p{Cf}]/u.test(v.name), "invalid_name");
    list(v.origins, 1, 20);
    v.origins.forEach(origin);
    unique(v.origins);
    requireThat(["active", "suspended"].includes(v.status), "invalid_status");
    list(v.paymentKeys, 1, 20);
    for (const k of v.paymentKeys) {
      shape(k, ["kid", "algorithm", "publicKey", "networks", "notBefore", "expiresAt"]);
      kid(k.kid);
      requireThat(k.algorithm === "Ed25519", "unsupported_algorithm");
      unb64(k.publicKey, 32);
      list(k.networks, 1, 2);
      k.networks.forEach(network);
      unique(k.networks);
      timestamp(k.notBefore);
      timestamp(k.expiresAt);
      requireThat(k.notBefore < k.expiresAt, "invalid_key_lifetime");
    }
    unique(v.paymentKeys.map((k) => k.kid));
  }
  function registry(v) {
    shape(v, ["version", "registryId", "sequence", "issuedAt", "expiresAt", "sourceCommit", "merchants", "revocations"]);
    requireThat(v.version === 1, "unsupported_version");
    id(v.registryId);
    requireThat(Number.isSafeInteger(v.sequence) && v.sequence > 0, "invalid_sequence");
    lifetime(v, 86400);
    string(v.sourceCommit, 64, /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/);
    list(v.merchants, 0, 1e4);
    v.merchants.forEach(merchant);
    unique(v.merchants.map((m) => m.id));
    unique(v.merchants.flatMap((m) => m.origins));
    list(v.revocations, 0, 1e5);
    for (const r of v.revocations) {
      shape(r, ["merchantId", "kid", "revokedAt", "reason"]);
      id(r.merchantId);
      kid(r.kid);
      timestamp(r.revokedAt);
      requireThat(r.revokedAt <= v.issuedAt, "future_revocation");
      requireThat(["compromised", "retired", "ownership-change", "policy"].includes(r.reason), "invalid_reason");
    }
    unique(v.revocations.map((r) => r.merchantId + "/" + r.kid));
  }
  function lifetime(v, max) {
    timestamp(v.issuedAt);
    timestamp(v.expiresAt);
    requireThat(v.issuedAt < v.expiresAt && v.expiresAt - v.issuedAt <= max, "invalid_lifetime");
  }
  function fresh(v, now) {
    timestamp(now);
    requireThat(v.issuedAt <= now + 60 && now < v.expiresAt, "expired_or_future");
  }
  function invoice(v) {
    shape(v, ["version", "registryId", "merchantId", "kid", "origin", "network", "invoiceId", "issuedAt", "expiresAt", "paymentUri"], ["challenge"]);
    requireThat(v.version === 1, "unsupported_version");
    id(v.registryId);
    id(v.merchantId);
    kid(v.kid);
    origin(v.origin);
    network(v.network);
    string(v.invoiceId, 128, /^[A-Za-z0-9_-]+$/);
    lifetime(v, 900);
    string(v.paymentUri, 16384, /^zcash:/);
    if (v.challenge !== void 0) unb64(v.challenge, 32);
  }
  function proof(v) {
    shape(v, ["version", "registryId", "merchantId", "kid", "origin", "recordSha256", "challenge", "issuedAt", "expiresAt"]);
    requireThat(v.version === 1, "unsupported_version");
    id(v.registryId);
    id(v.merchantId);
    kid(v.kid);
    origin(v.origin);
    string(v.recordSha256, 64, /^[a-f0-9]{64}$/);
    unb64(v.challenge, 32);
    lifetime(v, 86400);
  }

  // ../open-zcash-merchant-payments/src/jws.js
  function decodeJws(compact, purpose, max = 32768) {
    requireThat(typeof compact === "string" && compact.length <= max, "jws_size");
    const parts = compact.split(".");
    requireThat(parts.length === 3, "invalid_jws");
    const headerBytes = unb64(parts[0]);
    requireThat(headerBytes.length <= 512, "header_size");
    const header = strictJSON(text(headerBytes), 512);
    shape(header, ["alg", "typ", "kid"]);
    kid(header.kid);
    requireThat(header.alg === "Ed25519", "unsupported_algorithm");
    requireThat(header.typ === purpose, "wrong_purpose");
    const payloadBytes = unb64(parts[1]);
    return { header, payloadBytes, signature: unb64(parts[2], 64), signingInput: utf8(parts[0] + "." + parts[1]) };
  }
  async function verifyJws(decoded, publicKey) {
    const key = await crypto.subtle.importKey("raw", unb64(publicKey, 32), "Ed25519", false, ["verify"]);
    requireThat(await crypto.subtle.verify("Ed25519", key, decoded.signature, decoded.signingInput), "invalid_signature");
    return strictJSON(text(decoded.payloadBytes), decoded.payloadBytes.length);
  }
  var payloadDigest = (decoded) => digest(decoded.payloadBytes);

  // ../open-zcash-merchant-payments/src/zip321.js
  async function parsePaymentUri(uri, network2, validateAddress) {
    network(network2);
    requireThat(typeof validateAddress === "function", "address_validator_required");
    requireThat(typeof uri === "string" && utf8(uri).length <= 16384 && uri.startsWith("zcash:"), "invalid_uri");
    const match = /^zcash:([A-Za-z0-9]*)(?:\?([^#]*))?$/.exec(uri);
    requireThat(match, "invalid_uri");
    const params = /* @__PURE__ */ new Map();
    if (match[2] !== void 0) {
      requireThat(match[2].length > 0, "invalid_uri");
      for (const item of match[2].split("&")) {
        const eq = item.indexOf("=");
        requireThat(eq > 0, "invalid_uri");
        const name = item.slice(0, eq);
        const raw = item.slice(eq + 1);
        requireThat(["address", "amount", "memo", "label", "message"].includes(name), "unsupported_uri_parameter");
        requireThat(!params.has(name), "duplicate_uri_parameter");
        if (name === "label" || name === "message") {
          requireThat(/^(?:[A-Za-z0-9._~!$'()*+,;:@-]|%[a-fA-F0-9]{2})*$/.test(raw), "invalid_uri_text");
          let decoded;
          try {
            decoded = decodeURIComponent(raw);
          } catch {
            requireThat(false, "invalid_uri_text");
          }
          requireThat(!/[\p{Cc}\p{Cf}]/u.test(decoded), "invalid_uri_text");
          params.set(name, decoded);
        } else params.set(name, raw);
      }
    }
    requireThat(!(match[1] && params.has("address")), "duplicate_uri_parameter");
    const address = match[1] || params.get("address");
    requireThat(typeof address === "string" && /^[A-Za-z0-9]+$/.test(address), "invalid_address");
    const amount = params.get("amount");
    requireThat(typeof amount === "string" && /^\d+(?:\.\d{1,8})?$/.test(amount) && amount.length <= 32, "invalid_amount");
    const [whole, fraction = ""] = amount.split(".");
    const zatoshis = BigInt(whole) * 100000000n + BigInt(fraction.padEnd(8, "0"));
    requireThat(zatoshis > 0n && zatoshis <= 2100000000000000n, "invalid_amount");
    const memo = params.get("memo");
    const memoBytes = memo === void 0 || memo === "" ? new Uint8Array() : unb64(memo);
    requireThat(memoBytes.length <= 512, "invalid_memo");
    const validation = await validateAddress(address, network2);
    requireThat(validation && validation.network === network2 && validation.shielded === true, "invalid_or_unshielded_address");
    return freeze({
      address,
      amountZatoshis: zatoshis.toString(),
      memoBase64url: memo ?? "",
      ...params.has("label") ? { label: params.get("label") } : {},
      ...params.has("message") ? { message: params.get("message") } : {}
    });
  }

  // ../open-zcash-merchant-payments/src/index.js
  var registries = /* @__PURE__ */ new WeakSet();
  var nowSeconds = () => Math.floor(Date.now() / 1e3);
  function assertCheckpoint(previous, next) {
    requireThat(Number.isSafeInteger(next.sequence) && next.sequence > 0 && typeof next.digest === "string", "invalid_checkpoint");
    if (previous) {
      requireThat(previous.registryId === next.registryId, "registry_mismatch");
      requireThat(next.sequence >= previous.sequence, "registry_rollback");
      requireThat(next.sequence !== previous.sequence || next.digest === previous.digest, "registry_equivocation");
    }
  }
  async function verifyRegistry(compact, { trust, state, now = nowSeconds() }) {
    timestamp(now);
    requireThat(typeof state?.accept === "function", "durable_state_required");
    requireThat(Number.isSafeInteger(trust.minimumSequence) && trust.minimumSequence > 0, "invalid_trust");
    requireThat(Array.isArray(trust.roots) && new Set(trust.roots.map((r) => r.kid)).size === trust.roots.length, "invalid_trust");
    const decoded = decodeJws(compact, "zcash-merchant-registry+jws", 4 * 1024 * 1024);
    const root = trust.roots.find((r) => r.kid === decoded.header.kid);
    requireThat(root, "unknown_registry_key");
    const payload = await verifyJws(decoded, root.publicKey);
    registry(payload);
    fresh(payload, now);
    requireThat(payload.registryId === trust.registryId, "registry_mismatch");
    requireThat(payload.sequence >= trust.minimumSequence, "registry_rollback");
    const checkpoint = freeze({ registryId: payload.registryId, sequence: payload.sequence, digest: await payloadDigest(decoded) });
    await state.accept(checkpoint);
    const result = freeze({ ...payload, checkpoint });
    registries.add(result);
    return result;
  }
  async function verifyInvoice(compact, options) {
    const { registry: snapshot, network: network2, context, validateAddress, now = nowSeconds() } = options;
    requireThat(registries.has(snapshot), "verified_registry_required");
    fresh(snapshot, now);
    const decoded = decodeJws(compact, "zcash-merchant-invoice+jws");
    const untrusted = strictJSON(text(decoded.payloadBytes));
    invoice(untrusted);
    requireThat(decoded.header.kid === untrusted.kid, "key_id_mismatch");
    requireThat(untrusted.registryId === snapshot.registryId, "registry_mismatch");
    requireThat(untrusted.network === network2, "network_mismatch");
    const record = snapshot.merchants.find((m) => m.id === untrusted.merchantId);
    requireThat(record && record.status === "active", "merchant_unavailable");
    requireThat(record.origins.includes(untrusted.origin), "origin_not_registered");
    const key = record.paymentKeys.find((k) => k.kid === untrusted.kid);
    requireThat(key, "unknown_merchant_key");
    requireThat(key.networks.includes(network2) && now >= key.notBefore && now < key.expiresAt && untrusted.issuedAt >= key.notBefore && untrusted.expiresAt <= key.expiresAt, "key_not_valid");
    requireThat(!snapshot.revocations.some((r) => r.merchantId === record.id && r.kid === key.kid), "key_revoked");
    const payload = await verifyJws(decoded, key.publicKey);
    fresh(payload, now);
    requireThat(context && ["browser", "import"].includes(context.kind), "invalid_context");
    if (context.kind === "browser") {
      requireThat(payload.origin === context.origin, "browser_origin_mismatch");
      requireThat(typeof context.challenge === "string" && payload.challenge === context.challenge, "challenge_mismatch");
    } else {
      requireThat(payload.challenge === void 0, "session_invoice_requires_browser");
    }
    const payment = await parsePaymentUri(payload.paymentUri, network2, validateAddress);
    return freeze({
      invoice: payload,
      payment,
      merchantName: record.name,
      verification: context.kind === "browser" ? "issuer-and-browser-origin" : "issuer-only",
      digest: await payloadDigest(decoded),
      replayKey: `${payload.registryId}/${payload.merchantId}/${payload.invoiceId}`,
      validUntil: Math.min(payload.expiresAt, snapshot.expiresAt, key.expiresAt)
    });
  }
  async function verifyRegistrationProof(compact, { record, recordBytes, expected, now = nowSeconds() }) {
    merchant(record);
    const parsed = strictJSON(text(recordBytes));
    requireThat(JSON.stringify(parsed) === JSON.stringify(record), "record_bytes_mismatch");
    const decoded = decodeJws(compact, "zcash-merchant-registration+jws");
    const key = record.paymentKeys.find((k) => k.kid === decoded.header.kid);
    requireThat(key, "unknown_merchant_key");
    const payload = await verifyJws(decoded, key.publicKey);
    proof(payload);
    fresh(payload, now);
    const hash = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", recordBytes)), (b) => b.toString(16).padStart(2, "0")).join("");
    requireThat(payload.recordSha256 === hash && payload.merchantId === record.id && payload.kid === key.kid, "proof_record_mismatch");
    requireThat(record.origins.includes(payload.origin), "origin_not_registered");
    for (const field of ["registryId", "merchantId", "kid", "origin", "recordSha256", "challenge", "issuedAt", "expiresAt"]) {
      requireThat(payload[field] === expected[field], "proof_challenge_mismatch");
    }
    return freeze(payload);
  }
  return __toCommonJS(index_exports);
})();
