// Only the signed issuer and its registered origin can be authenticated by a native link.
async function checkImportedInvoice(encoded) {
  try {
    const input = JSON.parse(atob(encoded));
    let checkpoint;
    const registry = await MerchantProtocol.verifyRegistry(input.registry, {
      now: input.now, trust: input.trust,
      state: {accept: async next => {
        MerchantProtocol.assertCheckpoint(input.previous || undefined, next);
        checkpoint = next;
      }}
    });
    const verified = await MerchantProtocol.verifyInvoice(input.invoice, {
      now: input.now, registry, network: "testnet", context: {kind: "import"},
      validateAddress: (address, network) => address === input.address && network === "testnet"
        ? {network, shielded: true} : null
    });
    window.verificationResult = {checkpoint, verified};
  } catch (error) {
    window.verificationResult = {error: String(error.code || error.message)};
  }
}
