// Tiamat URL builder: .NET 6+
//
//   var t = new Tiamat("https://i.site.com", Environment.GetEnvironmentVariable("TIAMAT_KEY")!,
//                      Environment.GetEnvironmentVariable("TIAMAT_SALT")!);
//   Console.WriteLine(t.Url("uploads/photo.jpg", new[] { "rs:fill:600:400", "g:face" }, "webp"));
using System;
using System.Collections.Generic;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

public sealed class Tiamat
{
    private readonly string _base;
    private readonly byte[] _key;
    private readonly byte[] _salt;
    private readonly byte[]? _encKey;

    public Tiamat(string baseUrl, string keyHex, string saltHex, string? encKeyHex = null)
    {
        _base = baseUrl.TrimEnd('/');
        _key = Convert.FromHexString(keyHex);
        _salt = Convert.FromHexString(saltHex);
        _encKey = string.IsNullOrEmpty(encKeyHex) ? null : Convert.FromHexString(encKeyHex);
    }

    /// <param name="options">e.g. { "rs:fill:300:200", "q:80" }</param>
    public string Url(string path, IEnumerable<string>? options = null, string? format = null)
    {
        path = path.TrimStart('/');
        string source;
        if (_encKey != null)
        {
            source = "enc/" + Encrypt(path);
        }
        else
        {
            source = string.Join("/", path.Split('/').Select(Uri.EscapeDataString));
            if (Regex.IsMatch(source, "^[a-z_]+:"))
                source = "plain/" + source;
        }
        if (!string.IsNullOrEmpty(format))
            source += "@" + format;

        var signed = "/" + string.Join("/", (options ?? Array.Empty<string>()).Append(source));
        var msg = _salt.Concat(Encoding.UTF8.GetBytes(signed)).ToArray();
        return $"{_base}/{B64(HMACSHA256.HashData(_key, msg))}{signed}";
    }

    private string Encrypt(string path)
    {
        var data = Encoding.UTF8.GetBytes(path);
        var nonce = HMACSHA256.HashData(_encKey!, Encoding.UTF8.GetBytes("tiamat-path-nonce\0").Concat(data).ToArray())[..12];
        var cipher = new byte[data.Length];
        var tag = new byte[16];
        using (var gcm = new AesGcm(_encKey!, 16))
            gcm.Encrypt(nonce, data, cipher, tag);
        return B64(nonce.Concat(cipher).Concat(tag).ToArray());
    }

    private static string B64(byte[] b) =>
        Convert.ToBase64String(b).TrimEnd('=').Replace('+', '-').Replace('/', '_');
}
