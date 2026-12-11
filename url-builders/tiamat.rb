# Tiamat URL builder: Ruby
#   t = Tiamat.new('https://i.site.com', ENV['TIAMAT_KEY'], ENV['TIAMAT_SALT'])
#   puts t.url('uploads/photo.jpg', ['rs:fill:600:400', 'g:face'], 'webp')
require 'base64'
require 'erb'
require 'openssl'

class Tiamat
  def initialize(base, key_hex, salt_hex, enc_key_hex = nil)
    @base = base.sub(%r{/+\z}, '')
    @key = [key_hex].pack('H*')
    @salt = [salt_hex].pack('H*')
    @enc_key = enc_key_hex && !enc_key_hex.empty? ? [enc_key_hex].pack('H*') : nil
  end

  def url(path, options = [], format = nil)
    path = path.sub(%r{\A/+}, '')
    if @enc_key
      source = "enc/#{encrypt(path)}"
    else
      source = path.split('/', -1).map { |s| ERB::Util.url_encode(s) }.join('/')
      source = "plain/#{source}" if source.match?(/\A[a-z_]+:/)
    end
    source += "@#{format}" if format && !format.empty?
    signed = '/' + [*options, source].join('/')
    sig = b64(OpenSSL::HMAC.digest('SHA256', @key, @salt + signed))
    "#{@base}/#{sig}#{signed}"
  end

  private

  def encrypt(path)
    nonce = OpenSSL::HMAC.digest('SHA256', @enc_key, "tiamat-path-nonce\0#{path}")[0, 12]
    c = OpenSSL::Cipher.new('aes-256-gcm').encrypt
    c.key = @enc_key
    c.iv = nonce
    c.auth_data = ''
    data = c.update(path) + c.final
    b64(nonce + data + c.auth_tag(16))
  end

  def b64(bin)
    Base64.urlsafe_encode64(bin, padding: false)
  end
end
