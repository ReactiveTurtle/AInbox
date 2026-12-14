using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using AInbox.TodoGraph;

var key = "ainbox_" + Convert.ToHexStringLower(RandomNumberGenerator.GetBytes(32));
var json = new JsonSerializerOptions { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
const string inbox = "/v1/consumer/inbox";
const string list = inbox + "?after=0&limit=50&includeInactive=false";
const long id = 9007199254740993;
const string empty = """{"items":[],"nextAfter":null}""";

var validationListener = new TcpListener(IPAddress.Loopback, 0) { ExclusiveAddressUse = true };
validationListener.Start();
try
{
    var port = ((IPEndPoint)validationListener.LocalEndpoint).Port.ToString(CultureInfo.InvariantCulture);
    var validationBase = $"http://127.0.0.1:{port}";
    // Invalid bases and keys are constructor-only: never send a request even if construction succeeds.
    foreach (var value in new[] {
        "http://127.0.0.1", "http://127.0.0.1/", $"https://127.0.0.1:{port}", $"http://localhost:{port}",
        $"http://127.0.0.2:{port}", $"http://0.0.0.0:{port}", $"http://[::1]:{port}", $"http://2130706433:{port}",
        $"http://127.1:{port}", $"http://127.0.0.1.example:{port}", $"http://user:pass@127.0.0.1:{port}",
        $"{validationBase}@elsewhere.example", $"{validationBase}/.", $"{validationBase}/%2e",
        $"{validationBase}//", $"{validationBase}?", $"{validationBase}/#", $"{validationBase}\\",
        $"{validationBase}\n", $"http://127.0.0.1:+{port}", "http://127.0.0.1:١٢", "http://127.0.0.1:0", "http://127.0.0.1:65536"
    })
        RejectArgument(() => new AInboxConsumerClient(value, key), "loopbackBase");
    foreach (var value in new[] { "", key + " ", key[..^1] + "\n", "not-a-consumer-key" })
        RejectArgument(() => new AInboxConsumerClient(validationBase + "/", value), "consumerKey");

    using var validation = new AInboxConsumerClient(validationBase + "/", key);
    await RejectAsync(() => validation.GetPageAsync(-1), "after");
    await RejectAsync(() => validation.GetPageAsync(limit: 0), "limit");
    await RejectAsync(() => validation.GetPageAsync(limit: 101), "limit");
    await RejectAsync(() => validation.MarkReadAsync(0), "id");
}
finally
{
    // No accept loop: any connection the client opened will still be pending.
    try { Check(!validationListener.Pending(), "input validation opened a TCP connection"); }
    finally { validationListener.Stop(); }
}
Console.WriteLine("PASS literal endpoint, key and argument validation with no connections");

// Valid max-length UTF-8 message with almost 6 MiB of JSON escaping, exact whitespace and a Unicode tail.
const string tail = "\n🙂 итог\n ";
var message = new string('\u0001', 1024 * 1024 - Encoding.UTF8.GetByteCount(tail)) + tail;
var entry = JsonSerializer.Serialize(new
{
    id, source = new { id = 7L, name = "Источник" }, title = "Задача завершена", message,
    sourceRef = new { projectId = "project", sessionId = "session", executionId = "execution", messageId = "message", requestId = "request" },
    createdAtMillis = 123L, readAtMillis = (long?)null, state = "active", canMarkRead = true,
}, json);
var activePage = FormattableString.Invariant($$"""{"items":[{{entry}}],"nextAfter":{{id}}}""");
var previousCulture = CultureInfo.CurrentCulture;
CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("ar-SA");
try
{
    await Exchange("GET", inbox + "?after=9007199254740992&limit=1&includeInactive=false", 200, activePage, async client =>
    {
        var page = await client.GetPageAsync(id - 1, 1);
        var item = page.Items.Single();
        Check(page.NextAfter == id && item.Id == id && item.Source.Id == 7 && item.Source.Name == "Источник" &&
            item.Title == "Задача завершена" && item.Message == message && item.CreatedAtMillis == 123 &&
            item.ReadAtMillis is null && item.CanMarkRead && item.State == "active" &&
            item.SourceRef is { ProjectId: "project", SessionId: "session", ExecutionId: "execution", MessageId: "message", RequestId: "request" },
            "full active page and all attribution expected");
    });
}
finally { CultureInfo.CurrentCulture = previousCulture; }
var inactive = """{"id":42,"source":{"id":7,"name":"Источник"},"title":"title","message":"body","sourceRef":null,"createdAtMillis":123,"readAtMillis":456,"state":"inactive","canMarkRead":false}""";
await Exchange("GET", inbox + "?after=12&limit=100&includeInactive=true", 200,
    $$"""{"items":[{{inactive}}],"nextAfter":null}""", async client =>
    {
        var page = await client.GetPageAsync(12, 100, true);
        Check(page.NextAfter is null && page.Items.Single() is { Id: 42, SourceRef: null, State: "inactive", CanMarkRead: false, ReadAtMillis: 456 },
            "inactive entry with nullable attribution expected");
    });
await Exchange("GET", list, 200, empty, async client =>
    Check((await client.GetPageAsync()) is { Items.Length: 0, NextAfter: null }, "authorized empty page expected"));
Console.WriteLine("PASS exact GET paging, full text/attribution, history, true empty page, no implicit PUT");

var marked = inactive.Replace("\"sourceRef\":null", "\"sourceRef\":{\"sessionId\":\"legacy-session\",\"messageId\":\"legacy-message\"}")
    .Replace("\"canMarkRead\":false", "\"canMarkRead\":true");
await Exchange("PUT", inbox + "/42/read", 200, marked, async client =>
    Check(await client.MarkReadAsync(42) is { Id: 42, Message: "body", ReadAtMillis: 456, CanMarkRead: true,
        SourceRef: { ProjectId: null, SessionId: "legacy-session", ExecutionId: null, MessageId: "legacy-message", RequestId: null } },
        "read receipt and legacy attribution expected"));
Console.WriteLine("PASS explicit bodyless PUT and common read timestamp");

const string remoteDetail = "fixture-only unexpected response detail";
foreach (var (status, failure) in new[] { (401, ConsumerFailure.Unauthorized), (403, ConsumerFailure.Forbidden),
    (503, ConsumerFailure.Unavailable), (400, ConsumerFailure.InvalidReply), (404, ConsumerFailure.InvalidReply) })
    await Exchange("GET", list, status, remoteDetail + key, client => Fails(() => client.GetPageAsync(), failure));
await Exchange("PUT", inbox + "/42/read", 404, remoteDetail + key, client => Fails(() => client.MarkReadAsync(42), ConsumerFailure.NotFound));
await Exchange("PUT", inbox + "/42/read", 403, remoteDetail + key, client => Fails(() => client.MarkReadAsync(42), ConsumerFailure.Forbidden));
foreach (var invalid in new[] { "null", "{}", "{", """{"items":[],"items":[],"nextAfter":null}""",
    """{"items":null,"nextAfter":null}""", """{"items":[null],"nextAfter":null}""", """{"items":[],"nextAfter":42}""",
    $$"""{"items":[{{inactive.Replace("\"source\":{\"id\":7,\"name\":\"Источник\"}", "\"source\":null")}}],"nextAfter":null}""",
    $$"""{"items":[{{inactive.Replace("inactive", "other")}}],"nextAfter":null}""",
    $$"""{"items":[{{inactive.Replace("\"body\"", "\"\\uD800\"").Replace("inactive", "active")}}],"nextAfter":null}""" })
    await Exchange("GET", list, 200, invalid, client => Fails(() => client.GetPageAsync(), ConsumerFailure.InvalidReply));
await Exchange("GET", list, 200, empty, client => Fails(() => client.GetPageAsync(), ConsumerFailure.InvalidReply), contentType: "text/plain");
await Exchange("PUT", inbox + "/42/read", 200, marked.Replace("456", "null"), client => Fails(() => client.MarkReadAsync(42), ConsumerFailure.InvalidReply));
await WithExchange("GET", list, (stream, ct) => stream.WriteAsync(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 33554433\r\nConnection: close\r\n\r\n"u8.ToArray(), ct).AsTask(),
    client => Fails(() => client.GetPageAsync(), ConsumerFailure.ResponseTooLarge));
await WithExchange("GET", list, async (stream, ct) =>
{
    await stream.WriteAsync("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n"u8.ToArray(), ct);
    var block = new byte[1024 * 1024];
    Array.Fill(block, (byte)' ');
    try { for (var i = 0; i < 33; i++) await stream.WriteAsync(block, ct); }
    catch (IOException) { /* Client can close as soon as its limit is exceeded. */ }
}, client => Fails(() => client.GetPageAsync(), ConsumerFailure.ResponseTooLarge));
Console.WriteLine("PASS sanitized auth/grant/missing/unavailable/invalid/oversize classifications");

var trap = new TcpListener(IPAddress.Loopback, 0);
trap.Start();
try
{
    var previousProxy = HttpClient.DefaultProxy;
    var proxy = new TrapProxy(new Uri($"http://{trap.LocalEndpoint}/"));
    HttpClient.DefaultProxy = proxy;
    try
    {
        await Exchange("GET", list, 302, "", client => Fails(() => client.GetPageAsync(), ConsumerFailure.InvalidReply),
            $"Location: http://{trap.LocalEndpoint}{inbox}\r\n");
        Check(!trap.Pending() && proxy.Calls == 0, "no proxy or redirected connections expected");
    }
    finally { HttpClient.DefaultProxy = previousProxy; }
}
finally { trap.Stop(); }
await WithExchange("PUT", inbox + "/42/read", (_, _) => Task.CompletedTask,
    client => Fails(() => client.MarkReadAsync(42), ConsumerFailure.Unavailable));
Console.WriteLine("PASS never use proxy, follow redirect, or replay a disconnected PUT");

var anchored = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
await WithExchange("GET", list, async (stream, ct) =>
{
    await stream.WriteAsync("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 99\r\nConnection: close\r\n\r\n{"u8.ToArray(), ct);
    anchored.SetResult();
    Check(await stream.ReadAsync(new byte[1], ct) == 0, "stalled response socket was not closed");
}, async client =>
{
    var clock = System.Diagnostics.Stopwatch.StartNew();
    var stalled = Fails(() => client.GetPageAsync(), ConsumerFailure.Unavailable);
    await anchored.Task.WaitAsync(TimeSpan.FromSeconds(4));
    await Fails(() => client.MarkReadAsync(42), ConsumerFailure.Busy);
    await stalled.WaitAsync(TimeSpan.FromSeconds(7));
    Check(clock.Elapsed >= TimeSpan.FromSeconds(4) && clock.Elapsed < TimeSpan.FromSeconds(9), "bounded body deadline expected");
});
Console.WriteLine($"PASS bounded body timeout and single in-flight request ({System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription})");

Task Exchange(string verb, string target, int status, string body, Func<AInboxConsumerClient, Task> call,
    string extraHeaders = "", string contentType = "application/json") => WithExchange(verb, target, async (stream, ct) =>
{
    var bytes = Encoding.UTF8.GetBytes(body);
    var headers = FormattableString.Invariant($"HTTP/1.1 {status} Fixture\r\nContent-Type: {contentType}\r\nContent-Length: {bytes.Length}\r\nConnection: close\r\n{extraHeaders}\r\n");
    await stream.WriteAsync(Encoding.ASCII.GetBytes(headers), ct);
    if (bytes.Length != 0)
    {
        try { await stream.WriteAsync(bytes, ct); }
        catch (IOException) when (status != 200) { /* Client can close without reading a failure body. */ }
    }
}, call);

async Task WithExchange(string verb, string target, Func<NetworkStream, CancellationToken, Task> reply,
    Func<AInboxConsumerClient, Task> call)
{
    var listener = new TcpListener(IPAddress.Loopback, 0);
    listener.Start();
    using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(12));
    async Task RespondAsync()
    {
        using var conn = await listener.AcceptTcpClientAsync(deadline.Token);
        await using var stream = conn.GetStream();
        using var reader = new StreamReader(stream, Encoding.ASCII, leaveOpen: true);
        Check(await reader.ReadLineAsync(deadline.Token) == $"{verb} {target} HTTP/1.1", "unexpected wire method, target or protocol");
        var header = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        while (true)
        {
            var line = await reader.ReadLineAsync(deadline.Token) ?? throw new Exception("Unexpected end of request headers.");
            if (line.Length == 0) break;
            var colon = line.IndexOf(':');
            Check(colon > 0 && header.TryAdd(line[..colon], line[(colon + 1)..].Trim()), "invalid/duplicate request header");
        }
        Check(header.GetValueOrDefault("Host") == listener.LocalEndpoint.ToString() &&
            header.GetValueOrDefault("Authorization") == "Bearer " + key &&
            header.GetValueOrDefault("Connection") == "close" &&
            header.Keys.All(name => new[] { "Host", "Authorization", "Connection", "Content-Length" }.Contains(name, StringComparer.OrdinalIgnoreCase)) &&
            header.GetValueOrDefault("Content-Length", "0") == "0", "unexpected wire headers or nonempty request body");
        await reply(stream, deadline.Token);
    }

    using var client = new AInboxConsumerClient($"http://{listener.LocalEndpoint}", key);
    var exchange = RespondAsync();
    try
    {
        await Task.WhenAll(exchange, call(client));
        Check(!listener.Pending(), "more than one wire connection for a single call");
    }
    finally { listener.Stop(); }
}

async Task Fails(Func<Task> call, ConsumerFailure expected)
{
    try { await call(); }
    catch (ConsumerException failure) when (failure.Failure == expected)
    {
        Check(failure.InnerException is null && failure.Message == $"AInbox consumer request failed: {expected}.", "unsanitized exception");
        return;
    }
    throw new Exception($"Expected {expected} failure.");
}

static void RejectArgument(Func<IDisposable> call, string parameter)
{
    try { using var unused = call(); }
    catch (ArgumentException error) when (error.ParamName == parameter) { return; }
    throw new Exception($"Expected invalid {parameter}.");
}

static async Task RejectAsync(Func<Task> call, string parameter)
{
    try { await call(); }
    catch (ArgumentException error) when (error.ParamName == parameter) { return; }
    throw new Exception($"Expected invalid {parameter}.");
}

static void Check(bool condition, string message)
{
    if (!condition) throw new Exception(message);
}

sealed class TrapProxy(Uri destination) : IWebProxy
{
    public int Calls { get; private set; }
    public ICredentials? Credentials { get; set; }
    public Uri GetProxy(Uri _) { Calls++; return destination; }
    public bool IsBypassed(Uri _) { Calls++; return false; }
}
