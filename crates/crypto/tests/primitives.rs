//! Keys, constant-time helpers, the RNG and stream erasure of `wing-crypto`.

use std::{
	io::{self, Cursor, Read, Seek, SeekFrom, Write},
	pin::Pin,
	task::{Context, Poll},
};

use generic_array::GenericArray;
use tokio::io::{AsyncRead, AsyncSeek, AsyncWrite, ReadBuf};
use typenum::{U32, U64};
use wing_crypto::{
	cloud::{OneShotDecryption, OneShotEncryption, SecretKey},
	ct::{Choice, ConstantTimeEq, ConstantTimeEqNull},
	erase::{erase, erase_sync},
	primitives::EncryptedBlock,
	CryptoRng, Error, Protected, Rng, SeedableRng,
};

fn key_bytes() -> [u8; 32] {
	std::array::from_fn(|i| u8::try_from(i).unwrap() + 1)
}

#[test]
fn secret_keys_convert_compare_and_hash() {
	let bytes = key_bytes();
	let key = SecretKey::try_from(bytes.as_slice()).expect("32 bytes make a key");

	assert_eq!(key.as_ref(), bytes.as_slice());
	assert_eq!(Vec::<u8>::from(&key), bytes.to_vec());
	assert_eq!(format!("{key:?}"), "SecretKey(<REDACTED>)");
	assert_eq!(key.to_hash(), blake3::hash(&bytes));

	let from_generic = SecretKey::from(GenericArray::<u8, U32>::from(bytes));
	assert!(from_generic == key);
	assert!(bool::from(from_generic.ct_eq(&key)));

	// A 64-byte array keeps its first 32 bytes.
	let mut long = [0xAA_u8; 64];
	long[..32].copy_from_slice(&bytes);
	assert!(SecretKey::from(GenericArray::<u8, U64>::from(long)) == key);

	let other = SecretKey::try_from([7u8; 32].as_slice()).unwrap();
	assert!(other != key);
	assert!(bool::from(other.ct_ne(&key)));

	let array: aead::array::Array<u8, U32> = (&key).into();
	assert!(SecretKey::new(array) == key);
	assert_eq!(Vec::<u8>::from(key.clone()), bytes.to_vec());
}

#[test]
fn secret_keys_reject_the_wrong_size() {
	for len in [0, 16, 31, 33, 64] {
		let err = SecretKey::try_from(vec![1u8; len].as_slice()).unwrap_err();
		assert!(matches!(err, Error::InvalidKeySize(n) if n == len), "{err}");
		assert_eq!(
			err.to_string(),
			format!("Invalid key size: expected 32 bytes, got {len}")
		);
	}
}

#[test]
fn one_shot_encryption_round_trips_and_rejects_tampering() {
	let mut rng = CryptoRng::from_seed([3; 32]);
	let key = SecretKey::generate(&mut rng);

	let block = key.encrypt(b"hello", &mut rng).unwrap();
	assert_eq!(block.cipher_text.len(), 5 + 16);
	assert_eq!(key.decrypt_owned(&block).unwrap(), b"hello");

	let mut tampered = block.clone();
	tampered.cipher_text[0] ^= 1;
	assert!(matches!(key.decrypt_owned(&tampered), Err(Error::Decrypt)));

	let wrong_key = SecretKey::try_from([9u8; 32].as_slice()).unwrap();
	assert!(matches!(
		wrong_key.decrypt_owned(&block),
		Err(Error::Decrypt)
	));

	let too_big = vec![0u8; EncryptedBlock::PLAIN_TEXT_SIZE + 1];
	let err = key.encrypt(&too_big, &mut rng).unwrap_err();
	assert!(matches!(err, Error::BlockTooBig(n) if n == too_big.len()));
}

#[test]
fn the_rng_is_deterministic_for_a_seed_and_fills_any_size() {
	let mut a = CryptoRng::from_seed([1; 32]);
	let mut b = CryptoRng::from_seed([1; 32]);
	assert_eq!(a.generate_fixed::<16>(), b.generate_fixed::<16>());
	assert_eq!(a.generate_vec(100), b.generate_vec(100));
	assert_eq!(a.next_u32(), b.next_u32());
	assert_eq!(a.next_u64(), b.next_u64());
	assert_eq!(a.generate_vec(0), Vec::<u8>::new());

	let mut fresh = CryptoRng::new().expect("the OS has entropy");
	let first = fresh.generate_vec(64);
	assert_eq!(first.len(), 64);
	assert_ne!(first, fresh.generate_vec(64));
	assert!(format!("{fresh:?}").starts_with("CryptoRng"));
}

#[test]
fn the_rng_works_through_the_old_rand_core_traits() {
	use old_rand_core::RngCore;

	let mut a = CryptoRng::from_seed([5; 32]);
	let mut b = CryptoRng::from_seed([5; 32]);
	assert_eq!(RngCore::next_u32(&mut a), Rng::next_u32(&mut b));
	assert_eq!(RngCore::next_u64(&mut a), Rng::next_u64(&mut b));

	let mut old = [0u8; 24];
	let mut new = [0u8; 24];
	RngCore::fill_bytes(&mut a, &mut old);
	Rng::fill_bytes(&mut b, &mut new);
	assert_eq!(old, new);

	RngCore::try_fill_bytes(&mut a, &mut old).unwrap();
	Rng::fill_bytes(&mut b, &mut new);
	assert_eq!(old, new);
}

#[test]
fn zeroizing_the_rng_reseeds_it() {
	use zeroize::Zeroize;

	let mut a = CryptoRng::from_seed([8; 32]);
	let mut b = CryptoRng::from_seed([8; 32]);
	a.zeroize();
	assert_ne!(a.generate_fixed::<32>(), b.generate_fixed::<32>());
}

#[test]
fn protected_values_hide_their_contents() {
	let secret = Protected::new(String::from("hunter2"));
	assert_eq!(secret.expose(), "hunter2");
	assert_eq!(format!("{secret:?}"), "[REDACTED]");

	let cloned = secret.clone();
	assert_eq!(cloned.into_inner(), "hunter2");
	secret.zeroize();

	let from: Protected<Vec<u8>> = vec![1, 2, 3].into();
	assert_eq!(from.expose(), &[1, 2, 3]);
}

#[test]
fn constant_time_comparisons_and_choices() {
	assert!(bool::from("abc".ct_eq(&"abc")));
	assert!(!bool::from("abc".ct_eq(&"abd")));
	assert!(!bool::from("abc".ct_eq(&"abcd")));
	assert!(bool::from(String::from("x").ct_eq(&String::from("x"))));
	assert!(bool::from([1u8, 2][..].ct_ne(&[1u8, 3][..])));
	assert!(!bool::from([1u8, 2][..].ct_eq(&[1u8, 2, 3][..])));
	assert!(bool::from(5u32.ct_eq(&5)));
	assert!(bool::from((-5i64).ct_ne(&5)));

	let yes = Choice::from(1);
	let no = Choice::from(0);
	assert_eq!(yes.unwrap_u8(), 1);
	assert_eq!(no.unwrap_u8(), 0);
	assert_eq!(Choice::from(7).unwrap_u8(), 1);
	assert!(bool::from(yes & yes));
	assert!(!bool::from(yes & no));
	assert!(bool::from(!no));

	let mut both = yes;
	both &= yes;
	assert!(bool::from(both));
	both &= no;
	assert!(!bool::from(both));

	assert!(bool::from([0u8; 4][..].ct_eq_null()));
	assert!(bool::from([0u8, 1][..].ct_ne_null()));
}

/// Which operation of a [`FailingStream`] fails.
#[derive(Clone, Copy)]
enum FailAt {
	/// The seek with this index (0 is the first rewind).
	Seek(usize),
	Write,
	Flush,
}

/// A stream over a buffer that fails one operation.
struct FailingStream {
	inner: Cursor<Vec<u8>>,
	fail: FailAt,
	seeks: usize,
}

impl FailingStream {
	fn new(len: usize, fail: FailAt) -> Self {
		Self {
			inner: Cursor::new(vec![0; len]),
			fail,
			seeks: 0,
		}
	}

	fn seek_fails(&mut self) -> bool {
		let index = self.seeks;
		self.seeks += 1;
		matches!(self.fail, FailAt::Seek(n) if n == index)
	}
}

fn broken() -> io::Error {
	io::Error::other("broken stream")
}

impl Read for FailingStream {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		self.inner.read(buf)
	}
}

impl Write for FailingStream {
	fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
		if matches!(self.fail, FailAt::Write) {
			return Err(broken());
		}
		self.inner.write(buf)
	}

	fn flush(&mut self) -> io::Result<()> {
		if matches!(self.fail, FailAt::Flush) {
			return Err(broken());
		}
		Ok(())
	}
}

impl Seek for FailingStream {
	fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
		if self.seek_fails() {
			return Err(broken());
		}
		self.inner.seek(pos)
	}
}

impl AsyncRead for FailingStream {
	fn poll_read(
		self: Pin<&mut Self>,
		_cx: &mut Context<'_>,
		buf: &mut ReadBuf<'_>,
	) -> Poll<io::Result<()>> {
		let this = self.get_mut();
		let n = this.inner.read(buf.initialize_unfilled())?;
		buf.advance(n);
		Poll::Ready(Ok(()))
	}
}

impl AsyncWrite for FailingStream {
	fn poll_write(
		self: Pin<&mut Self>,
		_cx: &mut Context<'_>,
		buf: &[u8],
	) -> Poll<io::Result<usize>> {
		Poll::Ready(Write::write(self.get_mut(), buf))
	}

	fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Write::flush(self.get_mut()))
	}

	fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
		Poll::Ready(Ok(()))
	}
}

impl AsyncSeek for FailingStream {
	fn start_seek(self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
		Seek::seek(self.get_mut(), position).map(drop)
	}

	fn poll_complete(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
		Poll::Ready(Ok(self.get_mut().inner.position()))
	}
}

/// The failures to inject for a stream of 10 bytes erased in one pass, with
/// the context each one reports.
const ERASE_FAILURES: [(FailAt, &str); 4] = [
	(FailAt::Seek(0), "Rewinding stream"),
	(FailAt::Write, "Writing last block to stream"),
	(FailAt::Flush, "Flushing stream"),
	(FailAt::Seek(1), "Final stream rewind"),
];

fn erase_context(err: Error) -> &'static str {
	match err {
		Error::EraseIo { context, source } => {
			assert_eq!(source.to_string(), "broken stream");
			context
		}
		other => panic!("expected an erase error, got {other}"),
	}
}

#[test]
fn erase_sync_reports_which_step_failed() {
	for (fail, expected) in ERASE_FAILURES {
		let mut stream = FailingStream::new(10, fail);
		let err = erase_sync(&mut stream, 10, 1).unwrap_err();
		assert_eq!(erase_context(err), expected);
	}

	// A full block fails in the block loop.
	let mut stream = FailingStream::new(1_048_576, FailAt::Write);
	let err = erase_sync(&mut stream, 1_048_576, 1).unwrap_err();
	assert_eq!(erase_context(err), "Writing random bytes to stream");
}

#[tokio::test]
async fn erase_overwrites_a_stream_and_rewinds_it() {
	let len = 1_048_576 + 10;
	let mut stream = FailingStream::new(len, FailAt::Seek(usize::MAX));
	let count = erase(&mut stream, len, 2).await.unwrap();
	assert_eq!(count, len * 2);
	assert_eq!(stream.inner.position(), 0);
	assert!(bool::from(stream.inner.get_ref().as_slice().ct_ne_null()));

	let mut empty = Cursor::new(Vec::new());
	assert_eq!(erase_sync(&mut empty, 0, 3).unwrap(), 0);
}

#[tokio::test]
async fn erase_reports_which_step_failed() {
	for (fail, expected) in ERASE_FAILURES {
		let mut stream = FailingStream::new(10, fail);
		let err = erase(&mut stream, 10, 1).await.unwrap_err();
		assert_eq!(erase_context(err), expected);
	}

	let mut stream = FailingStream::new(1_048_576, FailAt::Write);
	let err = erase(&mut stream, 1_048_576, 1).await.unwrap_err();
	assert_eq!(erase_context(err), "Writing random bytes to stream");
}
