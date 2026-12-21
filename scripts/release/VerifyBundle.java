import java.io.OutputStream;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.jar.JarFile;

class VerifyBundle {
	public static void main(String[] args) throws Exception {
		var digest = MessageDigest.getInstance("SHA-256");
		boolean manifest = false;
		try (var bundle = new JarFile(args[0], true)) {
			var entries = bundle.entries();
			while (entries.hasMoreElements()) {
				var entry = entries.nextElement();
				var name = entry.getName();
				if (entry.isDirectory() || name.matches("(?i)META-INF/(MANIFEST\\.MF|[^/]+\\.(SF|RSA|DSA|EC))")) continue;
				// JarFile authenticates each entry only after reading its entire stream.
				try (var data = bundle.getInputStream(entry)) {
					data.transferTo(OutputStream.nullOutputStream());
				}
				var signers = entry.getCodeSigners();
				if (signers == null || signers.length != 1) throw new SecurityException("Unsigned or ambiguous entry " + name);
				var cert = signers[0].getSignerCertPath().getCertificates().get(0);
				if (!HexFormat.of().formatHex(digest.digest(cert.getEncoded())).equals(args[1])) {
					throw new SecurityException("Unexpected AAB signer for " + name);
				}
				manifest |= name.equals("base/manifest/AndroidManifest.xml");
			}
		}
		if (!manifest) throw new SecurityException("Missing base manifest");
	}
}
