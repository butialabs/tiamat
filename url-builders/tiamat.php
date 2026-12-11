<?php
/**
 * Tiamat URL builder: PHP
 *
 *   $t = new Tiamat('https://i.site.com', getenv('TIAMAT_KEY'), getenv('TIAMAT_SALT'));
 *   echo $t->url('uploads/photo.jpg', ['rs:fill:600:400', 'g:face'], 'webp');
 */
final class Tiamat
{
    private string $key;
    private string $salt;
    private ?string $encKey;

    public function __construct(private string $base, string $keyHex, string $saltHex, ?string $encKeyHex = null)
    {
        $this->base = rtrim($base, '/');
        $this->key = hex2bin($keyHex);
        $this->salt = hex2bin($saltHex);
        $this->encKey = $encKeyHex ? hex2bin($encKeyHex) : null;
    }

    public function url(string $path, array $options = [], ?string $format = null): string
    {
        $path = ltrim($path, '/');
        if ($this->encKey !== null) {
            $source = 'enc/' . $this->encrypt($path);
        } else {
            $source = implode('/', array_map('rawurlencode', explode('/', $path)));
            if (preg_match('/^[a-z_]+:/', $source)) {
                $source = 'plain/' . $source;
            }
        }
        if ($format !== null) {
            $source .= '@' . $format;
        }
        $signed = '/' . implode('/', array_merge($options, [$source]));
        $sig = self::b64(hash_hmac('sha256', $this->salt . $signed, $this->key, true));
        return $this->base . '/' . $sig . $signed;
    }

    private function encrypt(string $path): string
    {
        $nonce = substr(hash_hmac('sha256', "tiamat-path-nonce\0" . $path, $this->encKey, true), 0, 12);
        $tag = '';
        $data = openssl_encrypt($path, 'aes-256-gcm', $this->encKey, OPENSSL_RAW_DATA, $nonce, $tag, '', 16);
        return self::b64($nonce . $data . $tag);
    }

    private static function b64(string $bin): string
    {
        return rtrim(strtr(base64_encode($bin), '+/', '-_'), '=');
    }
}
