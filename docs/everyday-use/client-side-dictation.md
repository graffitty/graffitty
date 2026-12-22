# Client-side dictation

Use a device-local Gemini or OpenAI key to transcribe audio directly with that provider.

## Set it up

1. On a desktop, choose **Edit → Client-side Dictation…**. On the connection screen, open **Settings → Client-side dictation**.
2. Choose **Gemini** or **OpenAI**, enter your API key and select **Save**.
3. Speak into the microphone. Review the live preview and tap **Stop** to finish.

On a phone or tablet, the same dialog opens when you tap the microphone and no key is usable: dictation is disabled or has no key on the server, or no key is saved on the device.

Each provider has its own key in the device credential store. **Use server** removes the active provider’s local key and returns to server dictation.

## Live transcription

| Provider | Live model |
| --- | --- |
| Gemini | `gemini-transcribe-live-1` (default), `gemini-3.5-transcribe-live` |
| OpenAI | `gpt-live-transcribe` |

Audio streams directly to the selected provider while you speak. Cancel closes the stream and discards the draft. If the connection fails, check the device key, quota and model access. Graffitty does not retry with server credentials.
