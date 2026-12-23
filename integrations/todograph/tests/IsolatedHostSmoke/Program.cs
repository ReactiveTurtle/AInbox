using System.Diagnostics;
using System.Net;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Http.Features;
using Microsoft.AspNetCore.StaticFiles;
using Microsoft.Extensions.Configuration;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using ModuleContracts.Plugins;
using TodoGraph.Plugins.Host;

const string Id = "ainbox-consumer-smoke-fixture";
const string RoutePrefix = $"/api/plugins/{Id}/projects/";
const string RouteSuffix = "/fixture-inbox";
const string MarkSuffix = "/read";
const string IngressRejected = "FixtureIngressRejected";
const string InboxPath = "/v1/consumer/inbox";
const string Query = "?after=10&limit=3&includeInactive=false";
const long EntryId = 11;
const long ReceiptMillis = 1234567890123;
const string BrowserTitle = "Synthetic <b>inbox item</b>";
const string BrowserMessage = "Read over <i>private HTTP</i>";
const string AssetRoute = $"/api/plugins/{Id}/assets/ui/main.js";
var browser = args.Length == 8 && args[1] == "--browser";
Require((args.Length == 1 || browser) && Directory.Exists(args[0]), "Supply the built fixture directory and, for browser mode, explicit inputs from verify.ps1.");
Require(!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("BOY_SCOUT_VERIFY_SESSION")), "Use invoke-verify.ps1.");
using var budget = new CancellationTokenSource(TimeSpan.FromSeconds(browser ? 200 : 45));
var token = budget.Token;
var owner = Guid.NewGuid();
var bearer = "ainbox_" + Convert.ToHexString(RandomNumberGenerator.GetBytes(32));
var root = Directory.CreateDirectory(Path.Combine(Directory.GetCurrentDirectory(), "runtime", Guid.NewGuid().ToString("N"))).FullName;
var settings = new SmokeSettings();
var route = $"{RoutePrefix}{owner}{RouteSuffix}";
var markRoute = $"{route}/{EntryId}{MarkSuffix}";
var contentRoute = $"/projects/{owner}/content";
var projectCatalog = $"/api/plugins/projects/{owner}";
if (browser)
{
    await RunBrowserAsync(invalidReceipt: false);
    await RunBrowserAsync(invalidReceipt: true);
}
else
{
    var state = new FakeState();
    var fake = CreateFake("fake", state);
    await RunStartedAsync(fake, token, () => RunScenariosAsync(fake, state));
}

WebApplication CreateFake(string folder, FakeState state)
{
    var fakeBuilder = LocalBuilder(Directory.CreateDirectory(Path.Combine(root, folder)).FullName);
    var fake = fakeBuilder.Build();
    fake.Run(async context =>
    {
        var request = context.Request;
        var isGet = request.Method == HttpMethods.Get;
        var isPut = request.Method == HttpMethods.Put;
        var getCall = isGet ? Interlocked.Increment(ref state.GetCalls) : 0;
        if (isPut) Interlocked.Increment(ref state.PutCalls);
        if (!(isGet && request.Path == InboxPath && request.QueryString.Value == Query ||
              isPut && string.Equals(context.Features.Get<IHttpRequestFeature>()?.RawTarget,
                  $"{InboxPath}/{EntryId}{MarkSuffix}", StringComparison.Ordinal)) ||
            request.Headers.Authorization.Count != 1 || request.Headers.Authorization[0] != "Bearer " + bearer ||
            context.Features.Get<IHttpRequestBodyDetectionFeature>()?.CanHaveBody != false)
        {
            Interlocked.Increment(ref state.BadCalls);
            context.Response.StatusCode = 400;
            return;
        }
        if (isPut)
        {
            Interlocked.CompareExchange(ref state.ReadAt, ReceiptMillis, 0);
            await context.Response.WriteAsJsonAsync(FakeEntry(Volatile.Read(ref state.ReadAt)), context.RequestAborted);
            return;
        }
        if (browser)
        {
            await context.Response.WriteAsJsonAsync(new { items = new[] { FakeEntry(Volatile.Read(ref state.ReadAt)), FakeEntry(0, allowed: false) }, nextAfter = (long?)null }, context.RequestAborted);
            return;
        }
        switch (getCall)
        {
            case 1:
            case 5:
                await context.Response.WriteAsJsonAsync(new { items = new[] { FakeEntry(Volatile.Read(ref state.ReadAt)) }, nextAfter = (long?)null }, context.RequestAborted);
                break;
            case 2:
                context.Response.ContentType = "application/json";
                await context.Response.WriteAsync("{", context.RequestAborted);
                break;
            default:
                context.Response.StatusCode = getCall == 3 ? 403 : 503;
                break;
        }
    });
    return fake;
}

object FakeEntry(long readAt, bool allowed = true) => new
{
    id = allowed ? EntryId : EntryId + 1, source = new { id = 2, name = "fixture" },
    title = !allowed ? "Synthetic item without mark-read permission" : browser ? BrowserTitle : "Synthetic inbox item",
    message = browser ? BrowserMessage : "Read over private HTTP", sourceRef = (object?)null, createdAtMillis = 12L,
    readAtMillis = readAt == 0 ? (long?)null : readAt,
    state = "active", canMarkRead = allowed
};

WebApplication CreateHost(string folder, Uri? fakeAddress)
{
    var state = Directory.CreateDirectory(Path.Combine(root, folder)).FullName;
    var packages = Path.Combine(state, "plugins");
    var plugin = Directory.CreateDirectory(Path.Combine(packages, Id)).FullName;
    foreach (var file in new[] { "plugin.json", "PluginFixture.dll", "PluginFixture.deps.json" })
        File.Copy(Path.Combine(args[0], file), Path.Combine(plugin, file));
    string? versionedAssetRoute = null;
    if (browser)
    {
        var manifestPath = Path.Combine(plugin, "plugin.json");
        var manifest = JsonNode.Parse(File.ReadAllText(manifestPath))!.AsObject();
        versionedAssetRoute = AssetRoute + "?v=" + manifest["version"]!.GetValue<string>();
        manifest["contributions"] = JsonSerializer.SerializeToNode(new[]
        {
            new { slot = "project.content", entry = "ui/main.js", element = "ainbox-smoke-inbox", order = 10 }
        });
        File.WriteAllText(manifestPath, manifest.ToJsonString());
        Directory.CreateDirectory(Path.Combine(plugin, "ui"));
        File.Copy(args[3], Path.Combine(plugin, "ui", "main.js"));
    }
    File.WriteAllText(Path.Combine(plugin, PluginInstallation.FileName), JsonSerializer.Serialize(
        new PluginInstallation(owner, "Fixture owner"), new JsonSerializerOptions(JsonSerializerDefaults.Web)));
    var builder = LocalBuilder(state);
    builder.Configuration["Plugins:DataDirectory"] = Path.Combine(state, "data");
    builder.Configuration["Plugins:ImportSnapshotsDirectory"] = Path.Combine(state, "imports");
    if (fakeAddress is not null)
    {
        builder.Configuration["AInboxSmoke:Mode"] = "ephemeral-fake-only";
        builder.Configuration["AInboxSmoke:Endpoint"] = fakeAddress.AbsoluteUri;
        builder.Configuration["AInboxSmoke:Bearer"] = bearer;
    }
    builder.Services.AddSingleton<IPluginProjectSettings>(settings);
    using var logs = LoggerFactory.Create(_ => { });
    var catalog = PluginCatalog.Discover(builder.Services, packages, logs.CreateLogger("fixture"));
    var host = builder.Build();
    var shellFiles = new Dictionary<string, (string File, string Type)>(StringComparer.Ordinal);
    if (browser)
    {
        var types = new FileExtensionContentTypeProvider();
        foreach (var file in Directory.EnumerateFiles(args[2], "*", SearchOption.AllDirectories))
        {
            var path = "/" + Path.GetRelativePath(args[2], file).Replace('\\', '/');
            if (types.TryGetContentType(file, out var type) && path != "/index.html")
                shellFiles.Add(path, (file, type));
        }
    }
    host.Use(next => context =>
    {
        var request = context.Request;
        if (!browser && AllowsFixtureRoute(request))
            return next(context);
        if (browser && request.Host.Host == "127.0.0.1" && request.Host.Port == BoundAddress(host).Port &&
            !request.Headers.ContainsKey("Authorization") && !request.Headers.ContainsKey("Proxy-Authorization") &&
            !request.Headers.ContainsKey("Cookie") && request.Headers.Origin.All(value => value == BoundAddress(host).GetLeftPart(UriPartial.Authority)) &&
            context.Features.Get<IHttpRequestBodyDetectionFeature>()?.CanHaveBody == false)
        {
            var target = context.Features.Get<IHttpRequestFeature>()?.RawTarget;
            if (request.Method == HttpMethods.Put && target == markRoute)
                return next(context);
            if (request.Method == HttpMethods.Get)
            {
                if (target == contentRoute)
                    return Results.File(Path.Combine(args[2], "index.html"), "text/html; charset=utf-8").ExecuteAsync(context);
                var assetPath = target is "/favicon.ico?v=4" or "/favicon.svg?v=4" ? target[..^4] : target;
                if (assetPath is not null && shellFiles.TryGetValue(assetPath, out var asset))
                    return Results.File(asset.File, asset.Type).ExecuteAsync(context);
                if (target == route || target == projectCatalog || target == "/api/plugins" ||
                    target == "/api/projects" || target == "/api/workshop/attention" ||
                    target == AssetRoute || target == versionedAssetRoute)
                    return next(context);
            }
        }

        return Results.Text(IngressRejected, statusCode: 403).ExecuteAsync(context);
    });
    catalog.Map(host);
    if (browser)
    {
        host.MapGet("/api/projects", () => new[] { new { id = owner, name = "Тестовый проект", fullPath = "" } });
        host.MapGet("/api/workshop/attention", () => new { items = Array.Empty<object>(), errors = Array.Empty<string>() });
    }
    return host;
}

static bool AllowsFixtureRoute(HttpRequest request)
{
    var path = request.Path.Value ?? "";
    if (!path.StartsWith(RoutePrefix, StringComparison.Ordinal)) return false;
    var relative = path.AsSpan(RoutePrefix.Length);
    if (request.Method == HttpMethods.Get && relative.EndsWith(RouteSuffix, StringComparison.Ordinal))
        return Segment(relative[..^RouteSuffix.Length]);
    if (request.Method != HttpMethods.Put || !relative.EndsWith(MarkSuffix, StringComparison.Ordinal)) return false;
    var entry = relative[..^MarkSuffix.Length];
    const string separator = RouteSuffix + "/";
    var split = entry.IndexOf(separator, StringComparison.Ordinal);
    return split > 0 && Segment(entry[..split]) && Segment(entry[(split + separator.Length)..]);

    static bool Segment(ReadOnlySpan<char> segment) => !segment.IsEmpty && segment.IndexOfAny('/', '\\', '%') < 0;
}

async Task<string> Expect(HttpClient client, string path, int status, string? text = null, HttpMethod? method = null, HttpContent? content = null)
{
    using var request = new HttpRequestMessage(method ?? HttpMethod.Get, path) { Content = content };
    using var response = await client.SendAsync(request, token);
    var body = await response.Content.ReadAsStringAsync(token);
    Require((int)response.StatusCode == status, $"Expected HTTP {status}, received {(int)response.StatusCode}.");
    Require(!body.Contains(bearer, StringComparison.Ordinal), "Fixture bearer leaked in a response.");
    Require(text is null || body == text, "Unexpected fixture failure response.");
    return body;
}

async Task RunScenariosAsync(WebApplication fake, FakeState state)
{
    var fakeAddress = BoundAddress(fake);
    var host = CreateHost("host", fakeAddress);
    await RunStartedAsync(host, token, async () =>
    {
        using var client = LocalClient(host);
        Require(client.BaseAddress != fakeAddress, "The listeners must use distinct owned ports.");
        await Expect(client, route, 403, IngressRejected, HttpMethod.Options);
        await Expect(client, "/api/plugins", 403, IngressRejected);
        ExpectCalls(state, 0, 0);
        Console.WriteLine("PASS fixture ingress rejects unsupported method and catalog path.");
        var wrongOwner = await Expect(client, $"{RoutePrefix}{Guid.NewGuid()}{RouteSuffix}?projectId={owner}", 403);
        Require(Code(wrongOwner) == "PluginNotAvailableForProject", "Expected TodoGraph's route owner guard.");
        await Expect(client, $"{RoutePrefix}not-a-guid{RouteSuffix}", 404);
        await settings.SetEnabledAsync(owner, Id, false, token);
        Require(Code(await Expect(client, route, 403)) == "PluginDisabledForProject", "Expected TodoGraph's disabled guard.");
        ExpectCalls(state, 0, 0);
        await settings.SetEnabledAsync(owner, Id, true, token);
        Console.WriteLine("PASS wrong owner, malformed route and project-disabled: zero outbound calls.");

        using var page = JsonDocument.Parse(await Expect(client, route, 200));
        var item = page.RootElement.GetProperty("items").EnumerateArray().Single();
        Require(item.GetProperty("id").GetInt64() == EntryId && item.GetProperty("message").GetString() == "Read over private HTTP" &&
            item.GetProperty("readAtMillis").ValueKind == JsonValueKind.Null && page.RootElement.GetProperty("nextAfter").ValueKind == JsonValueKind.Null,
            "Expected the untouched synthetic inbox item from fake AInbox.");
        ExpectCalls(state, 1, 0);
        Console.WriteLine("PASS actual isolated private GET through AInboxConsumerClient to fake AInbox.");
        await Expect(client, route, 502, "InvalidReply");
        await Expect(client, route, 403, "Forbidden");
        await Expect(client, route, 503, "Unavailable");
        ExpectCalls(state, 4, 0);
        Console.WriteLine("PASS malformed, denied and unavailable upstream replies: four exact GETs total, no mutation.");

        await Expect(client, markRoute, 403, IngressRejected); // GET cannot enter the explicit PUT route.
        await Expect(client, $"{markRoute}-unused", 403, IngressRejected, HttpMethod.Put);
        ExpectCalls(state, 4, 0);
        var wrongMark = $"{RoutePrefix}{Guid.NewGuid()}{RouteSuffix}/{EntryId}{MarkSuffix}?projectId={owner}";
        Require(Code(await Expect(client, wrongMark, 403, method: HttpMethod.Put)) == "PluginNotAvailableForProject",
            "Expected TodoGraph's route owner guard for mark-read.");
        await settings.SetEnabledAsync(owner, Id, false, token);
        Require(Code(await Expect(client, markRoute, 403, method: HttpMethod.Put)) == "PluginDisabledForProject",
            "Expected TodoGraph's disabled guard for mark-read.");
        await settings.SetEnabledAsync(owner, Id, true, token);
        await Expect(client, $"{route}/0{MarkSuffix}", 400, "InvalidEntryId", HttpMethod.Put);
        await Expect(client, markRoute, 400, "UnexpectedRequestBody", HttpMethod.Put, new StringContent("{}"));
        ExpectCalls(state, 4, 0);
        Require(Volatile.Read(ref state.ReadAt) == 0, "Receipt changed before explicit mark-read.");
        Console.WriteLine("PASS rejected mark-read requests made no outbound calls.");

        using var receipt = JsonDocument.Parse(await Expect(client, markRoute, 200, method: HttpMethod.Put));
        Require(receipt.RootElement.GetProperty("id").GetInt64() == EntryId &&
            receipt.RootElement.GetProperty("readAtMillis").GetInt64() == ReceiptMillis, "Expected the exact fake mark-read receipt.");
        ExpectCalls(state, 4, 1);
        using var refreshed = JsonDocument.Parse(await Expect(client, route, 200));
        var refreshedItem = refreshed.RootElement.GetProperty("items").EnumerateArray().Single();
        Require(refreshedItem.GetProperty("id").GetInt64() == EntryId &&
            refreshedItem.GetProperty("readAtMillis").GetInt64() == ReceiptMillis, "Expected later GET to read the same receipt.");
        ExpectCalls(state, 5, 1);
        Console.WriteLine("PASS exactly one authenticated bodyless PUT returned the receipt; later GET read it without another PUT.");
    });

    var unconfigured = CreateHost("unconfigured", fakeAddress: null);
    await RunStartedAsync(unconfigured, token, async () =>
    {
        using var client = LocalClient(unconfigured);
        await Expect(client, route, 503, "FixtureNotConfigured");
        await Expect(client, markRoute, 503, "FixtureNotConfigured", HttpMethod.Put);
    });
    ExpectCalls(state, 5, 1);
    Console.WriteLine("PASS missing fixture configuration fails closed without an outbound call.");
}

async Task RunBrowserAsync(bool invalidReceipt)
{
    using var scenarioBudget = CancellationTokenSource.CreateLinkedTokenSource(token);
    scenarioBudget.CancelAfter(TimeSpan.FromSeconds(100));
    var scenarioToken = scenarioBudget.Token;
    var scenario = invalidReceipt ? "invalid-receipt" : "positive";
    var state = new FakeState();
    var fake = CreateFake($"browser-fake-{scenario}", state);
    await RunStartedAsync(fake, scenarioToken, async () =>
    {
        var host = CreateHost($"browser-host-{scenario}", BoundAddress(fake));
        await RunStartedAsync(host, scenarioToken, async () =>
        {
            ExpectCalls(state, 0, 0);
            Require(Volatile.Read(ref state.ReadAt) == 0, "Browser fixture did not start unread.");
            var start = new ProcessStartInfo("node.exe") { UseShellExecute = false };
            foreach (var value in new[] { args[4], BoundAddress(host).GetLeftPart(UriPartial.Authority), owner.ToString(), args[5], args[6], args[7], scenario })
                start.ArgumentList.Add(value);
            using var child = Process.Start(start) ?? throw new InvalidOperationException("Could not start browser verifier.");
            try
            {
                await child.WaitForExitAsync(scenarioToken);
                Require(child.ExitCode == 0, $"Browser verifier ({scenario}) exited {child.ExitCode}; see its stage diagnostics.");
            }
            finally
            {
                if (!child.HasExited) { child.Kill(entireProcessTree: true); await child.WaitForExitAsync(); }
            }
            ExpectCalls(state, 2, 1);
            Require(Volatile.Read(ref state.ReadAt) == ReceiptMillis, "Fake AInbox did not retain the exact receipt.");
            Console.WriteLine($"PASS independent fake upstream ({scenario}): two authenticated GETs and exactly one authenticated bodyless PUT; exact receipt retained.");
        });
    });
}

static void ExpectCalls(FakeState state, int gets, int puts) =>
    Require(Volatile.Read(ref state.GetCalls) == gets && Volatile.Read(ref state.PutCalls) == puts && Volatile.Read(ref state.BadCalls) == 0,
        $"Expected exactly {gets} valid outbound GET(s) and {puts} valid outbound PUT(s), with no other requests.");

static async Task RunStartedAsync(WebApplication app, CancellationToken token, Func<Task> run)
{
    var failed = false;
    try
    {
        await app.StartAsync(token);
        await run();
    }
    catch
    {
        failed = true;
        throw;
    }
    finally
    {
        try
        {
            using var cleanup = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            await app.StopAsync(cleanup.Token);
        }
        catch (Exception error) when (failed)
        {
            Console.Error.WriteLine($"Fixture stop also failed ({error.GetType().Name}).");
        }
        catch
        {
            failed = true;
            throw;
        }
        finally
        {
            try { await app.DisposeAsync(); }
            catch (Exception error) when (failed)
            {
                Console.Error.WriteLine($"Fixture disposal also failed ({error.GetType().Name}).");
            }
        }
    }
}

static WebApplicationBuilder LocalBuilder(string root)
{
    var builder = WebApplication.CreateSlimBuilder(new WebApplicationOptions { ContentRootPath = root, EnvironmentName = "Fixture" });
    builder.Configuration.Sources.Clear();
    builder.Configuration.AddInMemoryCollection();
    builder.Logging.ClearProviders();
    builder.WebHost.ConfigureKestrel(options => options.Listen(IPAddress.Loopback, 0));
    return builder;
}

static Uri BoundAddress(WebApplication app)
{
    var uri = new Uri(app.Urls.Single());
    Require(uri.Scheme == "http" && uri.Host == "127.0.0.1" && uri.Port > 0, "Expected one owned IPv4 loopback listener.");
    return uri;
}

static HttpClient LocalClient(WebApplication app) => new(new SocketsHttpHandler { AllowAutoRedirect = false, UseProxy = false })
{ BaseAddress = BoundAddress(app) };

static string? Code(string body)
{
    using var json = JsonDocument.Parse(body);
    return json.RootElement.GetProperty("code").GetString();
}

static void Require(bool condition, string message)
{
    if (!condition) throw new InvalidOperationException(message);
}

sealed class FakeState
{
    public int GetCalls, PutCalls, BadCalls;
    public long ReadAt;
}

sealed class SmokeSettings : IPluginProjectSettings
{
    private readonly HashSet<(Guid Project, string Plugin)> disabled = [];

    public Task<IReadOnlySet<string>> DisabledAsync(Guid projectId, CancellationToken token)
    {
        lock (disabled)
            return Task.FromResult<IReadOnlySet<string>>(disabled.Where(entry => entry.Project == projectId).Select(entry => entry.Plugin).ToHashSet());
    }

    public Task SetEnabledAsync(Guid projectId, string pluginId, bool enabled, CancellationToken token)
    {
        lock (disabled)
        {
            if (enabled) disabled.Remove((projectId, pluginId));
            else disabled.Add((projectId, pluginId));
        }
        return Task.CompletedTask;
    }
}
