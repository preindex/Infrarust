//! Small gateway client exposing only `/link` and `/unlink`.
use crate::limits::SlidingWindow;
use crate::store::{LinkBook, LinkError};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use twilight_gateway::{CloseFrame, Event, EventTypeFlags, Intents, Shard, ShardId, StreamExt};
use twilight_http::Client;
use twilight_model::{
    application::{
        command::Command,
        interaction::{Interaction, InteractionData},
    },
    channel::message::MessageFlags,
    gateway::payload::incoming::Ready,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        Id,
        marker::{ApplicationMarker, UserMarker},
    },
};

pub async fn run(
    token: String,
    http: Arc<Client>,
    links: Arc<LinkBook>,
    cancel: CancellationToken,
) {
    let application = match http.current_user().await {
        Ok(response) => match response.model().await {
            Ok(user) => user.id.cast(),
            Err(e) => {
                tracing::error!(error=%e, "Could not read Discord bot identity");
                return;
            }
        },
        Err(e) => {
            tracing::error!(error=%e, "Discord bot startup failed");
            return;
        }
    };
    let commands = match serde_json::from_value::<Vec<Command>>(serde_json::json!([
        {"name":"link","description":"Link your Minecraft account","type":1,"version":"1","options":[{"name":"code","description":"Code shown in Minecraft","type":3,"required":true}]},
        {"name":"unlink","description":"Remove your Minecraft account link","type":1,"version":"1"}
    ])) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error=%e,"Invalid Discord commands");
            return;
        }
    };
    if let Err(e) = http
        .interaction(application)
        .set_global_commands(&commands)
        .await
    {
        tracing::error!(error=%e,"Could not register Discord commands");
        return;
    }
    let mut shard = Shard::new(ShardId::ONE, token, Intents::GUILDS);
    let failures = SlidingWindow::new(5, Duration::from_secs(600));
    loop {
        tokio::select! {
            _=cancel.cancelled()=>break,
            event=shard.next_event(EventTypeFlags::INTERACTION_CREATE)=>match event {
                Some(Ok(Event::InteractionCreate(event)))=>answer(&http,application,&event.0,&links,&failures).await,
                Some(Ok(Event::Ready(Ready{..})))=>tracing::info!("Discord gateway connected"),
                Some(Err(err))=>tracing::warn!(error=%err,"Discord gateway error"), None=>break, _=>{}
            }
        }
    }
    shard.close(CloseFrame::NORMAL);
}

async fn answer(
    http: &Client,
    app: Id<ApplicationMarker>,
    interaction: &Interaction,
    links: &LinkBook,
    failures: &SlidingWindow,
) {
    let Some(InteractionData::ApplicationCommand(data)) = &interaction.data else {
        return;
    };
    let Some(user) = interaction.author_id() else {
        return;
    };
    let reply = match data.name.as_str() {
        "link" => {
            if !failures.allows(&user.get().to_string()) {
                "Too many failed codes. Try again in a few minutes.".to_owned()
            } else {
                let code=data.options.first().and_then(|o| if let twilight_model::application::interaction::application_command::CommandOptionValue::String(v)=&o.value {Some(v.as_str())} else {None});
                match code {
                    Some(code) => match links.redeem(code, &user.get().to_string()).await {
                        Ok(_) => {
                            "Your Discord account is linked. Rejoin Minecraft to verify membership."
                                .to_owned()
                        }
                        Err(LinkError::InvalidCode) => {
                            failures.record(&user.get().to_string());
                            "That code is invalid or expired. Rejoin Minecraft for a new code."
                                .into()
                        }
                        Err(LinkError::DiscordAlreadyLinked) => {
                            "This Discord account is already linked.".into()
                        }
                        Err(LinkError::MinecraftAlreadyLinked) => {
                            "That Minecraft account is already linked elsewhere.".into()
                        }
                        Err(e) => {
                            tracing::error!(error=%e,"Discord link persistence failed");
                            "Linking failed; try again later.".into()
                        }
                    },
                    None => "Provide the code shown in Minecraft.".into(),
                }
            }
        }
        "unlink" => match links.unlink(&user.get().to_string()).await {
            Ok(Some(_)) => "Your Minecraft account is unlinked.".into(),
            Ok(None) => "This Discord account has no link.".into(),
            Err(e) => {
                tracing::error!(error=%e,"Discord unlink persistence failed");
                "Unlink failed; try again later.".into()
            }
        },
        _ => return,
    };
    let response = InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(InteractionResponseData {
            content: Some(reply),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    };
    if let Err(e) = http
        .interaction(app)
        .create_response(interaction.id, &interaction.token, &response)
        .await
    {
        tracing::warn!(error=%e,"Discord command response failed");
    }
}

#[allow(dead_code)]
fn _user_marker(_: Id<UserMarker>) {}
