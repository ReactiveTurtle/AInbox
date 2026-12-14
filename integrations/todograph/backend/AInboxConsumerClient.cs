using System;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;
using System.Threading;
using System.Threading.Tasks;

namespace AInbox.TodoGraph;

internal sealed class AInboxConsumerClient : IDisposable
{
    private const string InboxPath = "v1/consumer/inbox";
    private const int MaxResponseBytes = 32 * 1024 * 1024;
    private static readonly HttpRequestOptionsKey<ConnectionAttempt> Attempt = new("AInboxConnectionAttempt");
    private readonly AuthenticationHeaderValue authorization;
    private readonly HttpClient http;
    private int inFlight;

    // Both inputs are server-side and explicit. The caller must supply a restricted consumer key.
    public AInboxConsumerClient(string loopbackBase, string consumerKey)
    {
        const string prefix = "http://127.0.0.1:";
        var portText = loopbackBase?.StartsWith(prefix, StringComparison.Ordinal) == true
            ? loopbackBase[prefix.Length..]
            : "";
        if (portText.EndsWith('/'))
            portText = portText[..^1];
        if (portText.Length is < 1 or > 5 || !portText.All(char.IsAsciiDigit) ||
            !int.TryParse(portText, NumberStyles.None, CultureInfo.InvariantCulture, out var port) || port is < 1 or > 65535)
            throw new ArgumentException("Supply an explicit http://127.0.0.1:<port> base.", nameof(loopbackBase));

        if (consumerKey is not { Length: 71 } || !consumerKey.StartsWith("ainbox_", StringComparison.Ordinal) ||
            !consumerKey.Skip(7).All(char.IsAsciiHexDigit))
            throw new ArgumentException("Supply an AInbox consumer key.", nameof(consumerKey));

        authorization = new AuthenticationHeaderValue("Bearer", consumerKey);
        var destination = new IPEndPoint(IPAddress.Loopback, port);
        http = new HttpClient(new SocketsHttpHandler
        {
            AllowAutoRedirect = false,
            UseProxy = false,
            UseCookies = false,
            ActivityHeadersPropagator = null,
            MaxResponseDrainSize = 0,
            ConnectCallback = (context, cancellationToken) => ConnectOnceAsync(context, destination, cancellationToken),
        })
        {
            BaseAddress = new Uri(FormattableString.Invariant($"{prefix}{port}/")),
            Timeout = Timeout.InfiniteTimeSpan, // The request deadline below also covers the body.
        };
    }

    public async Task<ConsumerPage> GetPageAsync(long after = 0, int limit = 50, bool includeInactive = false,
        CancellationToken cancellationToken = default)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(after);
        ArgumentOutOfRangeException.ThrowIfLessThan(limit, 1);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(limit, 100);

        var path = FormattableString.Invariant($"{InboxPath}?after={after}&limit={limit}&includeInactive={(includeInactive ? "true" : "false")}");
        var page = await SendAsync(HttpMethod.Get, path, ConsumerJson.Default.ConsumerPage, cancellationToken)
            .ConfigureAwait(false);
        if (page.Items.Length > limit)
            throw new ConsumerException(ConsumerFailure.InvalidReply);
        var previous = after;
        foreach (var item in page.Items)
        {
            if (!ValidEntry(item) || item.Id <= previous || (!includeInactive && item.State == "inactive"))
                throw new ConsumerException(ConsumerFailure.InvalidReply);
            previous = item.Id;
        }
        if (page.NextAfter is { } next && (page.Items.Length != limit || next != previous))
            throw new ConsumerException(ConsumerFailure.InvalidReply);
        return page;
    }

    public async Task<ConsumerEntry> MarkReadAsync(long id, CancellationToken cancellationToken = default)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(id);
        var item = await SendAsync(HttpMethod.Put, FormattableString.Invariant($"{InboxPath}/{id}/read"),
            ConsumerJson.Default.ConsumerEntry, cancellationToken).ConfigureAwait(false);
        if (!ValidEntry(item) || item.Id != id || item.ReadAtMillis is null)
            throw new ConsumerException(ConsumerFailure.InvalidReply);
        return item;
    }

    private async Task<T> SendAsync<T>(HttpMethod method, string path, JsonTypeInfo<T> type,
        CancellationToken cancellationToken) where T : class
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (Interlocked.Exchange(ref inFlight, 1) != 0)
            throw new ConsumerException(ConsumerFailure.Busy);

        try
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            deadline.CancelAfter(TimeSpan.FromSeconds(5));
            using var request = new HttpRequestMessage(method, path)
            {
                Version = HttpVersion.Version11,
                VersionPolicy = HttpVersionPolicy.RequestVersionExact,
            };
            request.Headers.Authorization = authorization;
            request.Headers.ConnectionClose = true;
            request.Options.Set(Attempt, new ConnectionAttempt());

            using var response = await http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token)
                .ConfigureAwait(false);
            if (response.StatusCode != HttpStatusCode.OK)
                throw new ConsumerException(response.StatusCode switch
                {
                    HttpStatusCode.Unauthorized => ConsumerFailure.Unauthorized,
                    HttpStatusCode.Forbidden => ConsumerFailure.Forbidden,
                    HttpStatusCode.NotFound when method == HttpMethod.Put => ConsumerFailure.NotFound,
                    _ when (int)response.StatusCode >= 500 => ConsumerFailure.Unavailable,
                    _ => ConsumerFailure.InvalidReply,
                });
            if (!string.Equals(response.Content.Headers.ContentType?.MediaType, "application/json", StringComparison.OrdinalIgnoreCase) ||
                response.Content.Headers.ContentEncoding.Count != 0)
                throw new ConsumerException(ConsumerFailure.InvalidReply);

            // A 1 MiB UTF-8 message can grow to 6 MiB in JSON. Give an explicit error on an
            // oversized aggregate page; the caller can request a smaller page at the same after.
            await response.Content.LoadIntoBufferAsync(MaxResponseBytes, deadline.Token).ConfigureAwait(false);
            using var body = await response.Content.ReadAsStreamAsync(deadline.Token).ConfigureAwait(false);
            return await JsonSerializer.DeserializeAsync(body, type, deadline.Token).ConfigureAwait(false)
                ?? throw new ConsumerException(ConsumerFailure.InvalidReply);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw new OperationCanceledException(cancellationToken);
        }
        catch (HttpRequestException error) when (error.HttpRequestError == HttpRequestError.ConfigurationLimitExceeded)
        {
            throw new ConsumerException(ConsumerFailure.ResponseTooLarge);
        }
        catch (Exception error) when (error is JsonException or FormatException ||
            error is HttpRequestException { HttpRequestError: HttpRequestError.InvalidResponse })
        {
            throw new ConsumerException(ConsumerFailure.InvalidReply);
        }
        catch (Exception error) when (error is HttpRequestException or IOException or OperationCanceledException)
        {
            throw new ConsumerException(ConsumerFailure.Unavailable);
        }
        finally
        {
            Volatile.Write(ref inFlight, 0);
        }
    }

    private static async ValueTask<Stream> ConnectOnceAsync(SocketsHttpConnectionContext context,
        IPEndPoint destination, CancellationToken cancellationToken)
    {
        // The handler can otherwise replay a bodyless request after an early disconnect.
        if (!context.InitialRequestMessage.Options.TryGetValue(Attempt, out var attempt) ||
            Interlocked.Exchange(ref attempt.Started, 1) != 0)
            throw new IOException("AInbox connection replay refused.");

        var socket = new Socket(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp);
        try
        {
            await socket.ConnectAsync(destination, cancellationToken).ConfigureAwait(false);
            return new NetworkStream(socket, ownsSocket: true);
        }
        catch
        {
            socket.Dispose();
            throw;
        }
    }

    private static bool ValidEntry(ConsumerEntry? entry) => entry is not null && entry.Id > 0 &&
        entry.Source.Id > 0 && entry.State is "active" or "inactive";

    public void Dispose() => http.Dispose();

    private sealed class ConnectionAttempt { public int Started; }
}

internal enum ConsumerFailure { Unauthorized, Forbidden, NotFound, Unavailable, InvalidReply, ResponseTooLarge, Busy }

internal sealed class ConsumerException(ConsumerFailure failure) : Exception($"AInbox consumer request failed: {failure}.")
{
    public ConsumerFailure Failure { get; } = failure;
}

internal sealed class ConsumerPage
{
    public required ConsumerEntry[] Items { get; init; }
    public required long? NextAfter { get; init; }
}

internal sealed class ConsumerEntry
{
    public required long Id { get; init; }
    public required ConsumerSource Source { get; init; }
    public required string Title { get; init; }
    public required string Message { get; init; }
    public required ConsumerSourceRef? SourceRef { get; init; }
    public required long CreatedAtMillis { get; init; }
    public required long? ReadAtMillis { get; init; }
    public required string State { get; init; }
    public required bool CanMarkRead { get; init; }
}

internal sealed class ConsumerSource
{
    public required long Id { get; init; }
    public required string Name { get; init; }
}

internal sealed class ConsumerSourceRef
{
    public string? ProjectId { get; init; }
    public string? SessionId { get; init; }
    public string? ExecutionId { get; init; }
    public string? MessageId { get; init; }
    public string? RequestId { get; init; }
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase,
    AllowDuplicateProperties = false, RespectNullableAnnotations = true, MaxDepth = 12)]
[JsonSerializable(typeof(ConsumerPage))]
[JsonSerializable(typeof(ConsumerEntry))]
internal sealed partial class ConsumerJson : JsonSerializerContext;
