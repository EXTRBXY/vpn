using System.Net;
using System.Net.Http.Headers;
using System.Reflection;
using System.Text;
using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;

namespace NothingVpn.Infrastructure.Ports;

public sealed class SubscriptionHttpFetcher : ISubscriptionFetcherPort
{
    private static readonly string UserAgent = BuildUserAgent();
    internal const int MaximumBodyBytes = 4 * 1024 * 1024;
    private readonly Func<bool, HttpMessageHandler> _handlerFactory;
    private readonly TimeSpan _timeout;

    public SubscriptionHttpFetcher() : this(CreateHandler, TimeSpan.FromSeconds(90)) { }

    internal SubscriptionHttpFetcher(Func<bool, HttpMessageHandler> handlerFactory, TimeSpan timeout)
    {
        _handlerFactory = handlerFactory;
        _timeout = timeout;
    }

    internal static HttpClientHandler CreateHandler(bool useSystemProxy) => new() { UseProxy = useSystemProxy };

    public async Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false,
        CancellationToken cancellationToken = default)
    {
        try
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            deadline.CancelAfter(_timeout);
            var token = deadline.Token;
            using var client = new HttpClient(_handlerFactory(useSystemProxy)) { Timeout = Timeout.InfiniteTimeSpan };
            client.DefaultRequestHeaders.UserAgent.ParseAdd(UserAgent);
            client.DefaultRequestHeaders.CacheControl = new CacheControlHeaderValue { NoCache = true };

            using var response = await client.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, token)
                .ConfigureAwait(false);

            var headers = ExtractHeaders(response.Headers);
            foreach (var h in response.Content.Headers)
                headers[h.Key] = string.Join(", ", h.Value);

            if (response.StatusCode != HttpStatusCode.OK || headers.ContainsKey("Content-Range"))
            {
                return new SubscriptionFetchResult
                {
                    StatusCode = (int)response.StatusCode,
                    Headers = headers,
                    Failure = response.StatusCode == HttpStatusCode.PartialContent || headers.ContainsKey("Content-Range")
                        ? SubscriptionFetchFailure.Incomplete
                        : SubscriptionFetchFailure.Transport
                };
            }

            var declaredLength = response.Content.Headers.ContentLength;
            if (declaredLength > MaximumBodyBytes)
                return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.TooLarge };

            // Enforce the limit on actual bytes too: Content-Length may be absent or incorrect.
            await using var stream = await response.Content.ReadAsStreamAsync(token).ConfigureAwait(false);
            using var buffer = new MemoryStream();
            var chunk = new byte[81920];
            while (true)
            {
                var read = await stream.ReadAsync(chunk.AsMemory(), token).ConfigureAwait(false);
                if (read == 0) break;
                if (buffer.Length + read > MaximumBodyBytes)
                    return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.TooLarge };
                buffer.Write(chunk, 0, read);
            }

            if (declaredLength is not null && buffer.Length != declaredLength)
                return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.Incomplete };

            token.ThrowIfCancellationRequested();
            var body = DecodeBody(buffer.ToArray(), response.Content.Headers.ContentType?.CharSet);
            return new SubscriptionFetchResult
            {
                Success = true,
                StatusCode = (int)response.StatusCode,
                Body = body,
                Headers = headers
            };
        }
        catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
        {
            return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.Timeout };
        }
        catch (Exception ex) when (ex is HttpRequestException or IOException)
        {
            cancellationToken.ThrowIfCancellationRequested();
            return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.Transport };
        }
        catch (ArgumentException)
        {
            return new SubscriptionFetchResult { Failure = SubscriptionFetchFailure.InvalidEncoding };
        }
    }

    private static string DecodeBody(byte[] bytes, string? charset)
    {
        var encoding = string.IsNullOrEmpty(charset) ? DetectEncoding(bytes) : Encoding.GetEncoding(charset.Trim('"'));
        var strict = Encoding.GetEncoding(encoding.CodePage, EncoderFallback.ExceptionFallback, DecoderFallback.ExceptionFallback);
        var preamble = encoding.GetPreamble();
        var start = bytes.AsSpan().StartsWith(preamble) ? preamble.Length : 0;
        return strict.GetString(bytes, start, bytes.Length - start);
    }

    private static Encoding DetectEncoding(ReadOnlySpan<byte> bytes)
    {
        Encoding[] withBom = [Encoding.UTF32, new UTF32Encoding(bigEndian: true, byteOrderMark: true), Encoding.Unicode, Encoding.BigEndianUnicode];
        foreach (var encoding in withBom)
            if (bytes.StartsWith(encoding.GetPreamble()))
                return encoding;
        return Encoding.UTF8;
    }

    private static Dictionary<string, string> ExtractHeaders(HttpResponseHeaders headers)
    {
        var dict = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var header in headers)
            dict[header.Key] = string.Join(", ", header.Value);
        return dict;
    }

    private static string BuildUserAgent()
    {
        var version = Assembly.GetEntryAssembly()?.GetName().Version?.ToString(3) ?? "1.0.0";
        return $"NothingVpn/{version}";
    }
}
