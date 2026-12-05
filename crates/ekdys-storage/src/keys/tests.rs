use super::*;
use crate::Limits;

// Public synthetic vector independently generated with OpenSSL 4.1.0 HKDF and
// EVP_chacha20_poly1305. Every byte here is test material, never a real key.
const VECTOR: &str = concat!(
    "454b4459534b4559",
    "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f",
    "8e63cc26030f15d2770191a3caa6872a9f9a5eca2cb668c209596043775d46ad",
    "6579ab69b323322f06495c2ebbb1df79",
);
const VECTOR_HASH: &str = "748a84298e177c69dfa14a49e6222d36c004908e443e4c23ee38ba31e6c388a4";
const VECTOR_BINDING: &str = "31f1255415a60ff91a8035d606e625278922daefe9f381fee9672c34dc45c3f9";
const EPOCH: u64 = 7;

fn decode<const N: usize>(value: &str) -> [u8; N] {
    assert_eq!(value.len(), N * 2);
    let mut decoded = [0; N];
    for (slot, digits) in decoded.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
        let text = std::str::from_utf8(digits).unwrap();
        *slot = u8::from_str_radix(text, 16).unwrap();
    }
    decoded
}

fn root() -> Zeroizing<[u8; KEY_BYTES]> {
    Zeroizing::new(std::array::from_fn(|index| index as u8))
}

fn context() -> Context {
    Context::new(
        std::array::from_fn(|index| 16 + index as u8),
        "dev.ekdys.records",
        "subject:synthetic",
        Limits::new(4, 262_144).unwrap(),
    )
    .unwrap()
}

fn vector() -> [u8; SEALED_KEY_BYTES] {
    decode(VECTOR)
}

fn vector_hash() -> [u8; 32] {
    decode(VECTOR_HASH)
}

fn open_vector() -> DataKey {
    SealedKey::open(&vector(), &vector_hash(), root(), &context(), EPOCH).unwrap()
}

fn rejected<T>(result: Result<T>, expected: &str) {
    assert_eq!(result.err(), Some(expected));
}

fn hexadecimal(bytes: &[u8]) -> Zeroizing<String> {
    let mut value = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        value.push(char::from(DIGITS[usize::from(byte >> 4)]));
        value.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    value
}

fn contains(contents: &[u8], value: &[u8]) -> bool {
    contents.windows(value.len()).any(|window| window == value)
}

#[test]
fn independent_openssl_vector_fixes_context_hkdf_aad_and_authenticated_dek() {
    let context = context();
    let binding = context_binding(&context).unwrap();
    assert_eq!(SEALED_KEY_BYTES, 88);
    assert_eq!(binding, decode::<32>(VECTOR_BINDING));
    let salt = std::array::from_fn(|index| 32 + index as u8);
    let plaintext = Zeroizing::new(std::array::from_fn(|index| 64 + index as u8));
    let sealed = seal(&root(), &binding, EPOCH, &salt, plaintext).unwrap();
    assert_eq!(sealed.as_bytes(), vector());
    assert_eq!(sealed.hash(), vector_hash());
    let key = open_vector().into_bytes(&context).unwrap();
    assert!(
        key.iter()
            .enumerate()
            .all(|(index, byte)| *byte == 64 + index as u8),
        "independent_synthetic_dek_mismatch"
    );
}

#[test]
fn every_context_field_binds_unsealing_and_the_consumed_key_then_correct_input_recovers() {
    let original = context();
    let mut wrong_store = original.clone();
    wrong_store.store_id[0] ^= 1;
    let mut wrong_plugin = original.clone();
    wrong_plugin.plugin = "dev.ekdys.other".into();
    let mut wrong_namespace = original.clone();
    wrong_namespace.namespace = "subject:other".into();
    let mut wrong_records = original.clone();
    wrong_records.limits = Limits::new(5, original.limits().max_bytes()).unwrap();
    let mut wrong_bytes = original.clone();
    wrong_bytes.limits = Limits::new(4, original.limits().max_bytes() + 1).unwrap();
    for wrong in [
        wrong_store,
        wrong_plugin,
        wrong_namespace,
        wrong_records,
        wrong_bytes,
    ] {
        rejected(
            SealedKey::open(&vector(), &vector_hash(), root(), &wrong, EPOCH),
            "storage_key_integrity",
        );
        rejected(
            open_vector().into_bytes(&wrong),
            "storage_key_context_failed",
        );
        assert!(open_vector().into_bytes(&original).is_ok());
    }

    // Without the two explicit lengths these valid names have identical joined
    // bytes. Their independently supplied full Contexts must remain distinct.
    let first = Context::new(*original.store_id(), "dev.ekdys.a", "bc", original.limits()).unwrap();
    let second =
        Context::new(*original.store_id(), "dev.ekdys.ab", "c", original.limits()).unwrap();
    assert_eq!(
        format!("{}{}", first.plugin(), first.namespace()),
        format!("{}{}", second.plugin(), second.namespace())
    );
    assert_ne!(
        context_binding(&first).unwrap(),
        context_binding(&second).unwrap()
    );
    let sealed = SealedKey::generate(root(), &first, EPOCH).unwrap();
    rejected(
        SealedKey::open(sealed.as_bytes(), &sealed.hash(), root(), &second, EPOCH),
        "storage_key_integrity",
    );
    assert!(
        SealedKey::open(sealed.as_bytes(), &sealed.hash(), root(), &first, EPOCH)
            .unwrap()
            .into_bytes(&first)
            .is_ok()
    );
}

#[test]
fn wrong_epoch_root_and_current_hash_reject_without_poisoning_original_material() {
    rejected(
        SealedKey::generate(root(), &context(), 0),
        "storage_key_epoch_invalid",
    );
    rejected(
        SealedKey::open(&[], &[0; 32], root(), &context(), 0),
        "storage_key_epoch_invalid",
    );
    rejected(
        SealedKey::open(&vector(), &vector_hash(), root(), &context(), EPOCH + 1),
        "storage_key_integrity",
    );
    let mut wrong_root = root();
    wrong_root[0] ^= 1;
    rejected(
        SealedKey::open(&vector(), &vector_hash(), wrong_root, &context(), EPOCH),
        "storage_key_integrity",
    );
    let replacement = SealedKey::generate(root(), &context(), EPOCH + 1).unwrap();
    rejected(
        SealedKey::open(&vector(), &replacement.hash(), root(), &context(), EPOCH),
        "storage_key_mismatch",
    );
    // A current external hash selects one exact envelope before AEAD. Restoring
    // the old hash too is deliberately outside this module's freshness claim.
    assert!(open_vector().into_bytes(&context()).is_ok());
    assert!(
        SealedKey::open(
            replacement.as_bytes(),
            &replacement.hash(),
            root(),
            &context(),
            EPOCH + 1,
        )
        .unwrap()
        .into_bytes(&context())
        .is_ok()
    );
}

#[test]
fn malformed_and_each_tampered_envelope_byte_reject_before_correct_recovery() {
    let original = vector();
    for length in [0, 7, 8, 39, 40, 71, 72, 87] {
        rejected(
            SealedKey::open(
                &original[..length],
                &vector_hash(),
                root(),
                &context(),
                EPOCH,
            ),
            "storage_key_format",
        );
    }
    let mut appended = original.to_vec();
    appended.push(0);
    rejected(
        SealedKey::open(
            &appended,
            &ciphertext_hash(&appended),
            root(),
            &context(),
            EPOCH,
        ),
        "storage_key_format",
    );
    for index in 0..SEALED_KEY_BYTES {
        let mut tampered = original;
        tampered[index] ^= 1;
        let format = index < HEADER.len();
        rejected(
            SealedKey::open(&tampered, &vector_hash(), root(), &context(), EPOCH),
            if format {
                "storage_key_format"
            } else {
                "storage_key_mismatch"
            },
        );
        // Recompute the public hash so the salt, body and tag each have to fail
        // authentication rather than merely failing the external selection.
        rejected(
            SealedKey::open(
                &tampered,
                &ciphertext_hash(&tampered),
                root(),
                &context(),
                EPOCH,
            ),
            if format {
                "storage_key_format"
            } else {
                "storage_key_integrity"
            },
        );
        assert!(open_vector().into_bytes(&context()).is_ok());
    }
}

#[test]
fn repeated_random_generation_yields_distinct_salts_and_deks_without_plaintext_exports() {
    let context = context();
    let first = SealedKey::generate(root(), &context, EPOCH).unwrap();
    let second = SealedKey::generate(root(), &context, EPOCH).unwrap();
    assert_ne!(
        &first.as_bytes()[SALT_START..KEY_START],
        &second.as_bytes()[SALT_START..KEY_START]
    );
    assert_ne!(first.hash(), second.hash());
    let first_key =
        SealedKey::open(first.as_bytes(), &first.hash(), root(), &context, EPOCH).unwrap();
    let second_key =
        SealedKey::open(second.as_bytes(), &second.hash(), root(), &context, EPOCH).unwrap();
    assert!(
        first_key.bytes.as_slice() != second_key.bytes.as_slice(),
        "random_dek_reused"
    );
    let root_bytes = root();
    let root_hex = hexadecimal(root_bytes.as_ref());
    for (sealed, key) in [(&first, &first_key), (&second, &second_key)] {
        let key_hex = hexadecimal(key.bytes.as_ref());
        for material in [
            key.bytes.as_slice(),
            key_hex.as_bytes(),
            root_bytes.as_slice(),
            root_hex.as_bytes(),
            context.store_id().as_slice(),
            context.plugin().as_bytes(),
            context.namespace().as_bytes(),
        ] {
            assert!(
                !contains(sealed.as_bytes(), material),
                "sealed_key_plaintext_visible"
            );
        }
    }
    assert!(first_key.into_bytes(&context).is_ok());
    assert!(second_key.into_bytes(&context).is_ok());
}
