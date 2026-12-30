import { mount, signal, Text, View } from "nsh";

function App() {
  const count = signal(0);
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-white">
      <Text class="text-2xl text-black">{() => `Count: ${count()}`}</Text>
      <View
        class="px-5 py-3 rounded-lg bg-blue-600 active:opacity-60"
        onPress={() => count.update((n) => n + 1)}
      >
        <Text class="text-base text-white">Tap</Text>
      </View>
    </View>
  );
}

mount(App);
