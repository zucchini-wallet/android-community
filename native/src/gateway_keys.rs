// SPDX-License-Identifier: Apache-2.0
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use jni::{
    JNIEnv,
    objects::{JByteArray, JObject},
    sys::{jboolean, jbyteArray},
};
use zeroize::Zeroizing;

fn signer(env: &JNIEnv, input: JByteArray) -> Option<SigningKey> {
    let bytes = Zeroizing::new(env.convert_byte_array(input).ok()?);
    Some(SigningKey::from_bytes(bytes.as_slice().try_into().ok()?))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_GatewayKeys_publicKey(
    env: JNIEnv,
    _: JObject,
    key: JByteArray,
) -> jbyteArray {
    signer(&env, key)
        .and_then(|k| env.byte_array_from_slice(k.verifying_key().as_bytes()).ok())
        .map_or(std::ptr::null_mut(), |a| a.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_GatewayKeys_sign(
    env: JNIEnv,
    _: JObject,
    key: JByteArray,
    message: JByteArray,
) -> jbyteArray {
    let signed = signer(&env, key).and_then(|k| {
        let message = env.convert_byte_array(message).ok()?;
        env.byte_array_from_slice(&k.sign(&message).to_bytes()).ok()
    });
    signed.map_or(std::ptr::null_mut(), |a| a.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_GatewayKeys_verify(
    env: JNIEnv,
    _: JObject,
    key: JByteArray,
    message: JByteArray,
    signature: JByteArray,
) -> jboolean {
    let valid = || {
        let pk: [u8; 32] = env.convert_byte_array(key).ok()?.try_into().ok()?;
        let signature = Signature::from_slice(&env.convert_byte_array(signature).ok()?).ok()?;
        let key = VerifyingKey::from_bytes(&pk).ok()?;
        key.verify_strict(&env.convert_byte_array(message).ok()?, &signature)
            .ok()
    };
    valid().is_some().into()
}
