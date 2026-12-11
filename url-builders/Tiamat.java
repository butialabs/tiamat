/*
 * Tiamat URL builder: Java 17+
 *
 *   var t = new Tiamat("https://i.site.com", System.getenv("TIAMAT_KEY"), System.getenv("TIAMAT_SALT"), null);
 *   System.out.println(t.url("uploads/photo.jpg", List.of("rs:fill:600:400", "g:face"), "webp"));
 */
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.HexFormat;
import java.util.List;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import javax.crypto.Cipher;
import javax.crypto.Mac;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;

public final class Tiamat {
    private static final Pattern SCHEME = Pattern.compile("^[a-z_]+:.*", Pattern.DOTALL);

    private final String base;
    private final byte[] key;
    private final byte[] salt;
    private final byte[] encKey;

    public Tiamat(String base, String keyHex, String saltHex, String encKeyHex) {
        this.base = base.replaceAll("/+$", "");
        this.key = HexFormat.of().parseHex(keyHex);
        this.salt = HexFormat.of().parseHex(saltHex);
        this.encKey = encKeyHex == null || encKeyHex.isEmpty() ? null : HexFormat.of().parseHex(encKeyHex);
    }

    public String url(String path, List<String> options, String format) {
        path = path.replaceAll("^/+", "");
        String source;
        if (encKey != null) {
            source = "enc/" + encrypt(path);
        } else {
            source = Arrays.stream(path.split("/", -1)).map(Tiamat::rawurlencode).collect(Collectors.joining("/"));
            if (SCHEME.matcher(source).matches()) {
                source = "plain/" + source;
            }
        }
        if (format != null && !format.isEmpty()) {
            source += "@" + format;
        }
        List<String> parts = new ArrayList<>(options);
        parts.add(source);
        String signed = "/" + String.join("/", parts);
        Mac mac = hmac(key);
        mac.update(salt);
        return base + "/" + b64(mac.doFinal(signed.getBytes(StandardCharsets.UTF_8))) + signed;
    }

    private String encrypt(String path) {
        byte[] data = path.getBytes(StandardCharsets.UTF_8);
        Mac mac = hmac(encKey);
        mac.update("tiamat-path-nonce\0".getBytes(StandardCharsets.UTF_8));
        byte[] nonce = Arrays.copyOf(mac.doFinal(data), 12);
        try {
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(encKey, "AES"), new GCMParameterSpec(128, nonce));
            byte[] sealed = c.doFinal(data); // ciphertext || tag
            byte[] out = Arrays.copyOf(nonce, nonce.length + sealed.length);
            System.arraycopy(sealed, 0, out, nonce.length, sealed.length);
            return b64(out);
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }

    private static Mac hmac(byte[] k) {
        try {
            Mac m = Mac.getInstance("HmacSHA256");
            m.init(new SecretKeySpec(k, "HmacSHA256"));
            return m;
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }

    private static String rawurlencode(String s) {
        return URLEncoder.encode(s, StandardCharsets.UTF_8)
                .replace("+", "%20").replace("*", "%2A").replace("%7E", "~");
    }

    private static String b64(byte[] b) {
        return Base64.getUrlEncoder().withoutPadding().encodeToString(b);
    }
}
