using System.Globalization;
using System.Runtime.Loader;
using AInbox.TodoGraph;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Http.Features;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Routing;
using Microsoft.Extensions.Configuration;
using Microsoft.Extensions.DependencyInjection;
using ModuleContracts.Plugins;

public sealed class Plugin : ITodoGraphPlugin
{
    public void ConfigureServices(IServiceCollection services)
    {
        if (AssemblyLoadContext.GetLoadContext(typeof(Plugin).Assembly)?.IsCollectible != true)
            throw new InvalidOperationException("The fixture must run in a private collectible generation.");
        services.AddSingleton(sp => new FixtureConnection(sp.GetRequiredService<IConfiguration>()));
    }

    public void MapEndpoints(IEndpointRouteBuilder endpoints)
    {
        endpoints.MapGet("/projects/{projectId:guid}/fixture-inbox", ReadAsync);
        endpoints.MapPut("/projects/{projectId:guid}/fixture-inbox/{entryId}/read", MarkReadAsync);
    }

    private static async Task<IResult> ReadAsync([FromServices] FixtureConnection connection, CancellationToken token)
    {
        if (connection.Client is not { } client)
            return Results.Text("FixtureNotConfigured", statusCode: 503);
        try
        {
            var page = await client.GetPageAsync(after: 10, limit: 3, cancellationToken: token);
            return Results.Json(page, ConsumerJson.Default.ConsumerPage);
        }
        catch (ConsumerException error)
        {
            return Failure(error);
        }
    }

    private static async Task<IResult> MarkReadAsync(string entryId, HttpContext context,
        [FromServices] FixtureConnection connection, CancellationToken token)
    {
        if (!long.TryParse(entryId, NumberStyles.None, CultureInfo.InvariantCulture, out var id) || id <= 0)
            return Results.Text("InvalidEntryId", statusCode: 400);
        if (context.Features.Get<IHttpRequestBodyDetectionFeature>()?.CanHaveBody != false)
            return Results.Text("UnexpectedRequestBody", statusCode: 400);
        if (connection.Client is not { } client)
            return Results.Text("FixtureNotConfigured", statusCode: 503);

        try
        {
            var receipt = await client.MarkReadAsync(id, token);
            return Results.Json(receipt, ConsumerJson.Default.ConsumerEntry);
        }
        catch (ConsumerException error)
        {
            return Failure(error);
        }
    }

    private static IResult Failure(ConsumerException error) => Results.Text(error.Failure.ToString(), statusCode: error.Failure switch
    {
        ConsumerFailure.Forbidden => 403,
        ConsumerFailure.NotFound => 404,
        ConsumerFailure.Unavailable => 503,
        _ => 502
    });

    private sealed class FixtureConnection : IDisposable
    {
        public FixtureConnection(IConfiguration config)
        {
            if (config["AInboxSmoke:Mode"] == "ephemeral-fake-only" &&
                config["AInboxSmoke:Endpoint"] is { Length: > 0 } endpoint &&
                config["AInboxSmoke:Bearer"] is { Length: > 0 } bearer)
                Client = new AInboxConsumerClient(endpoint, bearer);
        }

        public AInboxConsumerClient? Client { get; }
        public void Dispose() => Client?.Dispose();
    }
}
